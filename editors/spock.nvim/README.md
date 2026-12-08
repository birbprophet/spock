# spock.nvim

File detection, syntax highlighting and comment support for `*.spock`, using
Neovim's built-in syntax engine. No parser downloads or language server required.

## Install with LazyVim / lazy.nvim

Create `~/.config/nvim/lua/plugins/spock.lua` with:

```lua
return {
  {
    "leostera/spock",
    name = "spock.nvim",
    lazy = false,
    config = function(plugin)
      vim.opt.runtimepath:append(plugin.dir .. "/editors/spock.nvim")
      vim.cmd("runtime! ftdetect/spock.vim")
    end,
  },
}
```

Restart Neovim and run `:Lazy sync`. lazy.nvim downloads and updates the repository
for you; no manual clone is needed. This also works with plain lazy.nvim: add the
inner plugin table to your existing spec.

The plugin lives in a repository subdirectory, so the config adds that directory to
`runtimepath` and loads its file detection. `lazy = false` makes detection available
before opening a `.spock` file. No `setup()` call or Spock CLI is needed for highlighting.

## Load a local checkout

If you already have a checkout, point lazy.nvim at the plugin directory:

```lua
{
  dir = "/absolute/path/to/spock/editors/spock.nvim",
  lazy = false,
}
```

Or link it into Neovim's native startup packages, then restart Neovim:

```sh
mkdir -p ~/.local/share/nvim/site/pack/spock/start
ln -s /absolute/path/to/spock/editors/spock.nvim \
  ~/.local/share/nvim/site/pack/spock/start/spock.nvim
```

Open a `.spock` file. `:set filetype?` should report `spock`; syntax highlighting
must be enabled (`:syntax enable` if your configuration disables it).
Your existing indentation settings and theme are preserved.

Highlights declarations, control/quantifier keywords, built-in types and temporal
calls, model settings, numbers (including `u64`/`i32` suffixes), operators and nested
block comments. Sets the buffer's `commentstring` to `// %s` and restores local
comment settings when switching filetypes.

This is syntax support only, not an LSP or Tree-sitter plugin. See
[the shared editor tests](../README.md#maintain-the-syntax) to change the grammar.
