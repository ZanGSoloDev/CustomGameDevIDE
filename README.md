# CustomGameDevIDE (prototype)

A code editor for Godot, written in Rust, with no AI in it. It completes names that exist and leaves the thinking to you.

## Run

    cargo run --release

Pass a folder to open it: `cargo run --release -- "D:\path\to\project"`. Set your Godot executables from the File menu.

## Keys

| Action | Key |
| --- | --- |
| Go to definition | Ctrl+Click, F12, Ctrl+B |
| Go back | Alt+Left |
| Switch header/source, or script/scene | Alt+O |
| Rename | F2, Shift+F6 |
| Go to file or symbol | Ctrl+P |
| Suggestions | Ctrl+Space |
| Accept suggestion | Enter, or Tab to replace the whole word |
| Comment line | Ctrl+/ |
| Save, close tab | Ctrl+S, Ctrl+W |
| Run, stop | F5, Shift+F5 |

## Code map

| File | Job |
| --- | --- |
| `src/project.rs` | Reads scenes, input actions, autoloads and script symbols |
| `src/api.rs` | Godot's class list, from `assets/godot_api.json` |
| `src/lexer.rs` | Tokenizer for colours, completion and rename |
| `src/infer.rs` | Works out the type left of a dot |
| `src/complete.rs` | Suggestions, fuzzy matching and ranking |
| `src/nav.rs` | Go to definition, file switching, rename |
| `src/lsp.rs` | Client for Godot's language server |
| `src/runlog.rs` | Runs the game and parses its output |
| `src/app.rs`, `src/theme.rs` | The window |

## Tests

    cargo test

The tests in `tests/godot.rs` need Godot: set `GODOT` to its executable and run `cargo test --test godot -- --ignored`.

## Updating to a new Godot version

    godot --headless --dump-extension-api
    cargo run --example trim_api -- extension_api.json assets/godot_api.json
