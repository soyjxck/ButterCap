# License texts missing from crates.io packages

These crates name a license but don't ship its text. `xtask/src/notices.rs` adds the files below to `ThirdPartyNotices.txt` and stops packaging if any crate has no text. Each file is an unmodified copy from the source commit recorded in the published crate.

| File | Crates | Source |
| --- | --- | --- |
| `accesskit-MIT.txt`, `accesskit-chromium.txt` | accesskit 0.25.2 | [f302622](https://github.com/AccessKit/accesskit/tree/f3026222559c7f5f46d8f25cb7404de68eb149f0) |
| `accesskit-MIT.txt`, `accesskit-chromium.txt` | accesskit_consumer 0.39.3, accesskit_windows 0.35.3 | [6d0a5fe](https://github.com/AccessKit/accesskit/tree/6d0a5fef47a2b4a4395b8689eb6db9d35874f7f8) |
| `anes-MIT.txt` | anes 0.1.6 | [378ac74](https://github.com/zrzka/anes-rs/tree/378ac7461ecac29fde9e10df7b08359d1315a9ad) |
| `lyon-MIT.txt` | lyon_geom 1.0.20 | [db98d26](https://github.com/nical/lyon/tree/db98d26a1a90076a7a894262dcb51117eef643c8) |
| `lyon-MIT.txt` | lyon_path 1.0.19 | [56219c9](https://github.com/nical/lyon/tree/56219c95c658d4f39de7b190d98e57d5773ba241) |
| `plotters-MIT.txt` | plotters, plotters-backend and plotters-svg 0.3.7 | [cb7791f](https://github.com/plotters-rs/plotters/tree/cb7791f6814024d85aa6f9968e73051a4b295bf0) |
| `profiling-MIT.txt` | profiling and profiling-procmacros 1.0.18 | [8271551](https://github.com/aclysma/profiling/tree/8271551172eb6fa4cba47369aedd93790c623df9) |
| `seahash-MIT.txt` | seahash 4.1.0 | [3088c5c](https://gitlab.redox-os.org/redox-os/seahash/-/tree/3088c5c912b70b586d27bf553fbe964e025a2c89), the next commit, which only adds this missing text |
| `taffy-MIT.txt` | taffy 0.16.1 | [d0ab9cf](https://github.com/DioxusLabs/taffy/tree/d0ab9cf7344d702d2d24774d31e5237bde989c14) |
| `rust-MIT.txt` | Rust standard library | [20ddd01](https://github.com/rust-lang/rust/tree/20ddd0171), Rust 1.100.1 |

After updating one of these crates, compare the text at its new commit and change the version in `notices.rs`.
