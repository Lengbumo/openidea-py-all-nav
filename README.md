# Python `__all__` Navigation for OpenIDEA

Adds **Go to Definition** (⌘B / Ctrl+Click) for names written as string literals in a Python module's `__all__`:

```python
from pkg._impl import Service

__all__ = ["Service"]  # Ctrl+Click / ⌘B on "Service"
```

Python's basedpyright language server does not treat those strings as symbol references. This plugin adds a `definition` provider that:

1. Recognises a cursor inside a string of a module-level literal `__all__` (list, tuple or set; `= [...]` and `+= [...]`).
2. Resolves the name to a top-level `def` / `class` / assignment in the same document.
3. Otherwise resolves it through the project's symbol index, using the document's `from ... import ...` statement to pick the right module.
4. If the index cannot resolve it (for example a re-export), falls back to the import binding on the import line.

It only returns results inside `__all__` strings and leaves all other navigation to the built-in Python language server.

## Build and link

Requires OpenIDEA 0.1.64 (plugin API 1.27) or newer, the `openidea-plugin` CLI, and Rust with the `wasm32-wasip2` target.

```sh
openidea-plugin build       # → dist/plugin.wasm, then check
openidea-plugin link        # load this folder in OpenIDEA
```

Then reload plugins in OpenIDEA: **Settings → Plugins → Reload** (or restart OpenIDEA). The plugin asks for **project.read** because that capability is required by `Project::symbols`, the project symbol index it queries to resolve `__all__` names to their definitions. It requests no network, process or file-write capability.

## Scope

- Only module-level `__all__` literal assignments; dynamically built exports are ignored.
- Handles basic list/tuple/set literal elements. A `__all__` assembled with calls or other expressions is not parsed.
- The cursor must be inside a string literal that contains a valid Python identifier.
- Results join the built-in Python language server's results. Nothing is shown outside `__all__` strings.

## Tests

```sh
cargo test
```
