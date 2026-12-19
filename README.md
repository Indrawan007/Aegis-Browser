# Aegis Browser Engine

Browser engine independen berbasis Rust dengan arsitektur privacy-first.

Dokumen utama:

- `PRD.md` — kebutuhan produk.
- `docs/architecture.md` — arsitektur target dan rencana bertahap.

Status saat ini: **Phase 1 (M1) — arena DOM dan parser HTML inkremental**.
`aegis-dom` dan `aegis-html` sudah berupa library dengan test, corpus, dan
harness fuzz; belum ada binary browser, CSS, layout, JavaScript, networking,
atau storage. Cakupan dan batasan parser didokumentasikan di
`docs/html-support.md`.

Crate workspace:

- `crates/aegis-core` — ID, geometry, origin/site, policy DTO.
- `crates/aegis-ipc` — pesan IPC bertipe dan codec frame berbatas.
- `crates/aegis-security` — capability, resource limit, trait sandbox.
- `crates/aegis-dom` — arena DOM generasional, mutasi, event target dasar.
- `crates/aegis-html` — tokenizer dan tree builder HTML inkremental.

## Verifikasi

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
python3 scripts/check_deps.py
```

Harness fuzz ada di `fuzz/` (di-exclude dari workspace) dan membutuhkan
`cargo-fuzz`; lihat `docs/html-support.md`.
# Aegis-Browser
