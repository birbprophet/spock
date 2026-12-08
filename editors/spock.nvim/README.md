# spock.nvim

Spock for Neovim: `*.spock` file detection, Tree-sitter highlighting and comment support.
No `setup()` call, language server or Spock CLI needed. Tree-sitter needs Neovim 0.11+
(ABI 15); nvim-treesitter's `main` branch needs Neovim 0.12+. Older Neovim can use the
regex fallback.

## Install with LazyVim / lazy.nvim

Add one line to your plugin spec, for example in `~/.config/nvim/lua/plugins/spock.lua`:

```lua
return { { "leostera/spock", lazy = false } }
```

Restart Neovim. lazy.nvim clones and updates the repository for you.

With [nvim-treesitter](https://github.com/nvim-treesitter/nvim-treesitter)'s `main`
branch installed, the first `.spock` file you open builds the Spock parser in the
background from the grammar in this repository, then switches the buffer to
Tree-sitter highlighting. After restarting Neovim following a plugin update that changes the grammar, the parser is
rebuilt the same way, so it always matches the highlighting queries. Building needs
what nvim-treesitter needs for any parser: the `tree-sitter` CLI and a C compiler.

Without nvim-treesitter, or until the parser is built, Spock buffers use the bundled
regex syntax. On nvim-treesitter's older `master` branch the parser is registered;
run `:TSInstall spock` once. Run `:checkhealth spock` to see which one you have and why.

To keep the regex syntax, set `vim.g.spock_treesitter = false` before opening a file.

## Folds and indentation

Tree-sitter folds and indentation queries ship with the plugin; Neovim leaves them off
until you opt in, as for any language:

```lua
vim.api.nvim_create_autocmd("FileType", {
  pattern = "spock",
  callback = function()
    vim.wo[0][0].foldexpr = "v:lua.vim.treesitter.foldexpr()"
    vim.wo[0][0].foldmethod = "expr"
    vim.bo.indentexpr = "v:lua.require'nvim-treesitter'.indentexpr()"
  end,
})
```

## Load a local checkout

Point lazy.nvim at a checkout of the repository:

```lua
{ dir = "/absolute/path/to/spock", lazy = false }
```

Or link the plugin directory into Neovim's native startup packages:

```sh
mkdir -p ~/.local/share/nvim/site/pack/spock/start
ln -s /absolute/path/to/spock/editors/spock.nvim \
  ~/.local/share/nvim/site/pack/spock/start/spock.nvim
```

## What you get

- Highlighting of declarations, `any`/`exists`/`all`/`choose`, built-in types including
  `Nat`, temporal calls, model settings, `use` paths, fixed-width literals such as
  `0u8`, operators and nested block comments.
- `commentstring` set to `// %s`; local comment settings and Tree-sitter highlighting are
  restored when the buffer switches to another filetype.
- Your theme's colors; no colorscheme required.

The grammar lives in [`editors/tree-sitter-spock`](../tree-sitter-spock), a standard
Tree-sitter grammar other editors can use too. See
[the shared editor tests](../README.md#maintain-the-syntax) to change either syntax.
