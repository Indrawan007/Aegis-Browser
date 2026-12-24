# Aegis Browser Engine

Browser engine independen berbasis Rust dengan arsitektur privacy-first.

Dokumen utama:

- `PRD.md` — kebutuhan produk.
- `docs/architecture.md` — arsitektur target dan rencana bertahap.

Platform yang didukung: **Linux** (x86_64; ARM64 menjadi target tetapi belum diuji di
CI). Windows dan macOS di luar cakupan.

Status saat ini: **Phase 4 library selesai; Phase 5 (M5) storage foundation
dimulai**. `aegis-js`, `aegis-webapi`, dan `aegis-network` sudah berupa library
dengan test. `aegis-storage` menambahkan SQLite storage terpartisi
(cookie/localStorage/permission/privacy event) sebagai library; belum ada
service proses/browser broker end-to-end, browser desktop, sandboxed process,
GPU/wgpu backend, atau policy engine penuh.
Cakupan parser didokumentasikan di `docs/html-support.md`; CSS/style di
`docs/css-support.md`; layout/paint/renderer di
`docs/layout-paint-support.md`; JS/Web API subset di
`docs/js-webapi-support.md`; network subset di `docs/network-support.md`;
storage subset di `docs/storage-support.md`.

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
- `crates/aegis-text` — font bundel (Latin, Yunani, Sirilik, Arab, Mandarin,
  Jepang, emoji), pengukuran teks, shaping Arab, dan rasterisasi glyph.
- `crates/aegis-compositor` — display list, layer/frame, codec `AEGISFR1`, dan
  software rasterizer RGBA8.
- `crates/aegis-renderer` — orkestrasi parse → style → layout → paint/frame →
  rasterisasi dengan invalidasi bertahap dan scroll tanpa relayout.
- `crates/aegis-js` — runtime ECMAScript (Boa) dengan binding host eksplisit dan limit eksekusi.
- `crates/aegis-webapi` — binding DOM/event/timer/console dan loader script klasik.
- `crates/aegis-network` — client HTTP/HTTPS ber-policy dengan validasi TLS, redirect aman, cache terpartisi, dan opsi DoH.
- `crates/aegis-storage` — storage SQLite terpartisi (cookie/localStorage/permission/privacy event) dengan isolasi partition dan pemulihan DB korup.
- `crates/aegis-privacy` — policy decision point untuk tracker/mixed-content/referrer/credential/partition.
- `crates/aegis-browser` — glue library awal (privacy + network + storage cookie adapter), belum proses browser penuh.

- `apps/aegis-snapshot` — program baris perintah eksperimental yang merender satu
  halaman web menjadi PNG lewat seluruh pipeline di atas.

## Mencoba: URL menjadi PNG

```sh
cargo run -p aegis-snapshot -- --no-sandbox https://example.com halaman.png
```

Pelacak umum diblokir secara bawaan. Opsi: `--width`, `--height`, `--full-page`,
`--block <domain>` untuk memblokir domain lain beserta subdomainnya, dan
`--allow <domain>` untuk pengecualian. Lihat `docs/snapshot-support.md`.

**Belum ada sandbox OS.** Karena itu program menolak berjalan kecuali pada build
debug dengan `--no-sandbox`. Gunakan hanya untuk halaman yang Anda percaya.

## Verifikasi

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
python3 scripts/check_deps.py
```

Harness fuzz ada di `fuzz/` (di-exclude dari workspace) dan membutuhkan
`cargo-fuzz`; target M3 `layout_paint` dan `image_decode` ditambahkan di samping target HTML/CSS/
style. Lihat `docs/html-support.md`, `docs/css-support.md`, dan
`docs/layout-paint-support.md`.
# Aegis-Browser
