# Windows 验收

```powershell
cargo test --release --locked
cargo clippy --release --locked --all-targets -- -D warnings
cargo run --release --example reader -- README.md
cargo run --release --bin jade-render -- README.md 605 "$env:TEMP/jade-rendered.png"
```

测试覆盖中英文换行、关闭换行、表格、图片、分割线、链接命中，以及 UTF-16 下的 emoji 选区和搜索。示例阅读器的快捷键与滚动条还应做手动验收。
