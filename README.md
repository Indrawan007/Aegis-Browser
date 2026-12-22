# Aegis Browser Engine

Browser engine independen berbasis Rust dengan arsitektur privacy-first.

Dokumen utama:

- `PRD.md` — kebutuhan produk.
- `docs/architecture.md` — arsitektur target dan rencana bertahap.

Status saat ini: **Phase 4 (M4, in progress) — JavaScript runtime/DOM bindings
dan network client** di atas fondasi M0-M3. `aegis-js`, `aegis-webapi`, dan
`aegis-network` sudah berupa library dengan test. Belum ada binary browser,
proses sandboxed end-to-end, GPU/wgpu backend, atau storage persisten.
Cakupan parser didokumentasikan di `docs/html-support.md`; CSS/style di
`docs/css-support.md`; layout/paint/renderer di
`docs/layout-paint-support.md`; JS/Web API subset di
`docs/js-webapi-support.md`; network subset di `docs/network-support.md`.

Crate workspace:

- `crates/aegis-core` — ID, geometry, origin/site, policy DTO.
- `crates/aegis-ipc` — pesan IPC bertipe dan codec frame berbatas.
- `crates/aegis-security` — capability, resource limit, trait sandbox.
- `crates/aegis-dom` — arena DOM generasional, mutasi, event target dasar.
- `crates/aegis-html` — tokenizer dan tree builder HTML inkremental.
- `crates/aegis-css` — tokenizer, parser, selector/media AST, tipe nilai CSS.
- `crates/aegis-style` — selector matching, cascade, inheritance, CSS
  variables, media query, dan computed style.
- `crates/aegis-layout` — box tree, block/inline/flex/grid layout, pengukuran
  teks deterministik, scroll offset, dan batas resource.
- `crates/aegis-compositor` — display list, layer/frame, codec `AEGISFR1`, dan
  software rasterizer RGBA8.
- `crates/aegis-renderer` — orkestrasi parse → style → layout → paint/frame →
  rasterisasi dengan invalidasi bertahap dan scroll tanpa relayout.
- `crates/aegis-js` — runtime ECMAScript (Boa) dengan binding host eksplisit dan limit eksekusi.
- `crates/aegis-webapi` — binding DOM/event/timer/console dan loader script klasik.
- `crates/aegis-network` — client HTTP/HTTPS ber-policy dengan validasi TLS, redirect aman, cache terpartisi, dan opsi DoH.

## Verifikasi

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
python3 scripts/check_deps.py
```

Harness fuzz ada di `fuzz/` (di-exclude dari workspace) dan membutuhkan
`cargo-fuzz`; target M3 `layout_paint` ditambahkan di samping target HTML/CSS/
style. Lihat `docs/html-support.md`, `docs/css-support.md`, dan
`docs/layout-paint-support.md`.
# Aegis-Browser
