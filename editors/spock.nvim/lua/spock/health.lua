local M = {}

function M.check()
  local health = vim.health
  local status = require('spock.treesitter').status()
  health.start('spock.nvim')
  if vim.filetype.match({ filename = 'model.spock' }) == 'spock' then
    health.ok('*.spock files are detected')
  else
    health.error('*.spock files are not detected', 'Check that spock.nvim is on runtimepath')
  end
  if not status.enabled then
    health.info('Tree-sitter disabled by vim.g.spock_treesitter = false; using regex syntax')
    return
  end
  if status.usable and (not status.nvim_treesitter or status.installed_revision == status.revision) then
    health.ok('Tree-sitter parser loaded and matches the highlighting queries')
    return
  end
  if status.usable then
    health.warn('Tree-sitter parser is older than the grammar', 'Open a .spock file or run :TSUpdate spock to rebuild it')
  else
    health.warn('No usable Tree-sitter parser; Spock buffers use regex syntax')
  end
  if not status.grammar then
    health.error('editors/tree-sitter-spock is missing next to the plugin', 'Install the whole leostera/spock repository')
  end
  if not status.nvim_treesitter then
    health.info('Install nvim-treesitter (main branch) to build the parser automatically')
  end
  if status.failed then
    health.warn('Automatic parser build did not complete',
      'Check the C compiler and tree-sitter CLI, then retry with :TSInstall spock')
  end
  if not status.tree_sitter_cli then
    health.warn('tree-sitter CLI not on PATH', 'Install tree-sitter-cli 0.26.1 or later and a C compiler')
  end
end

return M
