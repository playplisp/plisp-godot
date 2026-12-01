# Third-party code in the plugin binaries

The libraries in `bin/` are built from https://github.com/playplisp/plisp-godot (MIT) and include these crates,
unmodified:

- godot-rust (`godot`, `godot-core`, `godot-ffi` and related crates), MPL-2.0. Source:
  https://github.com/godot-rust/gdext
- The p'lisp runtime (`calc-core`), MIT OR Apache-2.0. Source: https://github.com/playplisp/plisp
- `num-bigint`, `num-integer`, `num-traits`, `glam`, `libc`, `memchr`, `aho-corasick`, `nanoserde`, `venial`,
  `heck`, `unicode-ident` and `autocfg`, each MIT, Apache-2.0 or Unlicense as stated in its own crate.
