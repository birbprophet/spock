#!/usr/bin/env node
// End-to-end acceptance of the README's one-line spec through real lazy.nvim and
// nvim-treesitter. No mocks, user configuration changes, or network fetches: lazy clones
// a private Git snapshot of the candidate plugin, then builds its actual C parser.
import { strict as assert } from 'node:assert';
import { spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const editors = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const project = resolve(editors, '..');
const args = process.argv.slice(2);
function option(name, fallback) {
  const index = args.indexOf(name);
  if (index < 0) return fallback;
  const value = args[index + 1];
  if (!value) throw new Error(name + ' requires a path');
  return resolve(value);
}
const lazy = option('--lazy', join(homedir(), '.local/share/nvim/lazy/lazy.nvim'));
const treesitter = option('--treesitter', join(homedir(), '.local/share/nvim/lazy/nvim-treesitter'));
const foundNvim = spawnSync(process.platform === 'win32' ? 'where' : 'which', ['nvim'], { encoding: 'utf8' })
  .stdout?.trim().split(/\r?\n/)[0];
const nvim = option('--nvim', foundNvim || 'nvim');
for (const [name, path] of [['lazy.nvim', lazy], ['nvim-treesitter (main branch)', treesitter]]) {
  assert(existsSync(join(path, 'lua')), 'Pass --' + (name === 'lazy.nvim' ? 'lazy' : 'treesitter') + ' PATH to an installed ' + name);
}
const work = mkdtempSync(join(tmpdir(), 'spock Neovim '));
function run(command, values, options = {}) {
  const child = spawnSync(command, values, { encoding: 'utf8', timeout: 180000, ...options });
  assert.equal(child.status, 0, command + ' ' + values.join(' ') + '\n' + child.stdout + '\n' + child.stderr);
  return child;
}
try {
  const dependencies = join(work, 'dependencies');
  mkdirSync(dependencies);
  for (const [name, source] of [['lazy.nvim', lazy], ['nvim-treesitter', treesitter]]) {
    cpSync(source, join(dependencies, name), {
      recursive: true, filter: file => !file.includes('/.git/') && !file.endsWith('/.git'),
    });
  }
  const repo = join(work, 'repo');
  mkdirSync(repo);
  for (const path of ['plugin', 'editors/spock.nvim', 'editors/tree-sitter-spock']) {
    cpSync(join(project, path), join(repo, path), {
      recursive: true,
      filter: file => !file.includes('node_modules') && !file.endsWith('parser.so') && !file.endsWith('.o'),
    });
  }
  writeFileSync(join(repo, '.gitignore'), '/editors/tree-sitter-spock/parser.so\n');
  run('git', ['init', '-q', repo]);
  run('git', ['-C', repo, 'add', '.']);
  run('git', ['-C', repo, '-c', 'user.name=Fixture', '-c', 'user.email=fixture@localhost', 'commit', '-qm', 'candidate plugin']);

  const readme = readFileSync(join(editors, 'spock.nvim/README.md'), 'utf8');
  const spec = readme.split('```lua\n')[1]?.split('\n```')[0];
  assert(spec, 'README must include the install spec');
  writeFileSync(join(work, 'spec.lua'), spec);

  const source = `/* outer /* inner */ still a comment */
use lib/stock as stock;
const CAPACITY: Nat = 2;
struct State { free: Nat }
impl State {
    action init() -> State { State { free: CAPACITY } }
    action take(self) -> State {
        require self.free > 0;
        State { free: self.free - 1 }
    }
    action next(self) -> State { any n: 0..=1 { self.take(), self } }
    fn safe(self) -> Bool { exists n: Nat { n == self.free } }
}
model small { init = State::init; next = State::next; invariants = [State::safe]; }
`;
  const lines = source.trimEnd().split('\n');
  function probe(lineText, token, capture) {
    const row = lines.findIndex(line => line.includes(lineText));
    assert(row >= 0);
    return { line: row + 1, byteColumn: Buffer.byteLength(lines[row].slice(0, lines[row].indexOf(token))), capture };
  }
  const probes = [
    probe('const CAPACITY', 'Nat', 'type.builtin'),
    probe('fn safe', 'exists', 'keyword.operator'),
    probe('action next', 'any', 'keyword.operator'),
    probe('action next', 'take', 'function.method.call'),
    probe('use lib', 'lib', 'module'),
    probe('model small', 'invariants', 'property'),
    probe('/* outer', 'inner', 'comment'),
  ];
  const results = [];
  const cases = [
    { name: 'regex' },
    { name: 'treesitter', treesitter, expect_treesitter: true },
    { name: 'disabled', treesitter, enabled: false },
    { name: 'no-cli', treesitter, no_cli: true },
    { name: 'compiler-failure', treesitter, compiler_failure: true },
  ];
  for (const mode of cases) {
    const root = join(work, mode.name);
    mkdirSync(root);
    writeFileSync(join(root, 'fixture.spock'), source);
    writeFileSync(join(root, 'second.spock'), source);
    const config = {
      ...mode, root, lazy: join(dependencies, 'lazy.nvim'), repo, spec: join(work, 'spec.lua'),
      treesitter: mode.treesitter && join(dependencies, 'nvim-treesitter'),
      fixture: join(root, 'fixture.spock'), second: join(root, 'second.spock'),
      result: join(root, 'result.json'), probes,
      indent_line: lines.findIndex(line => line.includes('require self.free')) + 1,
      recover: mode.no_cli || mode.compiler_failure,
      original_path: process.env.PATH, original_cc: process.env.CC,
    };
    const env = {
      ...process.env,
      SPOCK_EDITOR_TEST: join(root, 'config.json'),
      XDG_CONFIG_HOME: join(root, 'config'), XDG_DATA_HOME: join(root, 'data'),
      XDG_STATE_HOME: join(root, 'state'), XDG_CACHE_HOME: join(root, 'cache'),
    };
    if (mode.no_cli) {
      // An actual PATH without the CLI, even on systems that install it in /usr/bin.
      const bin = join(root, 'bin');
      mkdirSync(bin);
      const git = run(process.platform === 'win32' ? 'where' : 'which', ['git']).stdout.trim().split(/\r?\n/)[0];
      symlinkSync(git, join(bin, 'git'));
      config.path = bin;
    }
    writeFileSync(join(root, 'config.json'), JSON.stringify(config));
    if (mode.compiler_failure) env.CC = join(root, 'compiler-does-not-exist');
    const child = run(nvim, ['--headless', '-u', join(editors, 'test/lazy.lua'), '-i', 'NONE', '-n'], { env });
    const result = JSON.parse(readFileSync(config.result, 'utf8'));
    assert.equal(result.error, undefined);
    assert.equal(result.cloned, true);
    assert.equal(result.plugin_clean, true, child.stdout + child.stderr);
    assert.equal(result.filetype, 'spock');
    assert.equal(result.commentstring, '// %s');
    assert.equal(result.treesitter, mode.expect_treesitter ?? false);
    if (mode.expect_treesitter) {
      assert.equal(result.highlighter, true);
      assert.equal(result.has_error, false);
      assert.equal(result.revision_matches, true);
      assert.equal(result.rebuilt, true);
      assert.equal(result.stops_on_filetype_change, true);
      assert.equal(result.original_indentexpr, '');
      assert.equal(result.original_foldmethod, 'manual');
      assert.equal(result.indentation, 8);
      assert(result.folds >= 3);
      for (const [index, p] of probes.entries()) {
        assert(result.captures[index].includes(p.capture), JSON.stringify({ probe: p, captures: result.captures[index] }));
      }
    } else {
      assert.equal(result.syntax, 'spock');
      if (mode.enabled === false) assert.equal(result.status.enabled, false);
      if (mode.no_cli) assert.equal(result.status.tree_sitter_cli, false);
      if (mode.compiler_failure) assert.equal(result.status.failed, true);
      if (config.recover) assert.equal(result.recovered, true, 'manual retry must recover without restarting');
    }
    results.push({ mode: mode.name, ...result });
  }
  console.log(JSON.stringify({ ok: true, results }, null, 2));
} finally {
  rmSync(work, { recursive: true, force: true });
}
