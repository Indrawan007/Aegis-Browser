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
(cookie/localStorage/permission/privacy event) sebagai library.
`aegis-desktop` adalah jendela browser pertama: cukup untuk membaca berita, blog, dan
dokumentasi di beberapa tab, mencari, dan mengisi formulir di situs sederhana. Cookie,
data situs, dan riwayat tersimpan tanpa enkripsi, dan bisa dihapus kapan saja; jendela privat
tidak menyimpan apa pun. Belum
aman untuk akun penting. Setiap halaman berjalan di proses terpisah dalam sandbox Linux. Belum ada proses terpisah per situs, GPU/wgpu backend
untuk halaman, atau policy engine penuh. Jendelanya didokumentasikan di `docs/desktop-support.md`.
Cakupan parser didokumentasikan di `docs/html-support.md`; CSS/style di
`docs/css-support.md`; layout/paint/renderer di
`docs/layout-paint-support.md`; JS/Web API subset di
`docs/js-webapi-support.md`; network subset di `docs/network-support.md`;
storage subset di `docs/storage-support.md`.

Crate workspace:

- `crates/aegis-core` — ID, geometry, origin/site, policy DTO.
- `crates/aegis-ipc` — pesan IPC bertipe, codec frame berbatas, dan channel antarproses.
- `crates/aegis-security` — capability, resource limit, dan sandbox Linux (seccomp) untuk renderer.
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
- `crates/aegis-storage` — storage SQLite terpartisi (cookie/localStorage/riwayat/permission/privacy event) dengan isolasi partition dan pemulihan DB korup.
- `crates/aegis-privacy` — policy decision point untuk tracker/mixed-content/referrer/credential/partition.
- `crates/aegis-browser` — glue library awal (privacy + network + storage cookie adapter), belum proses browser penuh.
- `crates/aegis-page` — membuka halaman di proses tersendiri dalam sandbox, lalu menggulir,
  mengubah ukuran, dan mencari tautan di dalamnya.

- `apps/aegis-desktop` — jendela browser eksperimental (egui).
- `apps/aegis-snapshot` — program baris perintah eksperimental yang merender satu
  halaman web menjadi PNG lewat seluruh pipeline di atas.

## Mencoba: jendela browser

```sh
cargo run --release -p aegis-desktop -- https://news.ycombinator.com
```

Membutuhkan Rust 1.95 atau lebih baru dan desktop Linux (X11 atau Wayland) dengan OpenGL.
Tersedia: tab, riwayat, jendela privat, izin per situs, bilah alamat, kembali, maju, muat ulang, gulir, klik, dan skrip yang terus berjalan. Lihat
`docs/desktop-support.md` untuk pintasan dan batasnya. Jangan dipakai untuk perbankan atau
akun penting.

## Mencoba: URL menjadi PNG

```sh
cargo run -p aegis-snapshot -- https://example.com halaman.png
```

Pelacak umum diblokir secara bawaan. Opsi: `--width`, `--height`, `--full-page`,
`--block <domain>` untuk memblokir domain lain beserta subdomainnya, dan
`--allow <domain>` untuk pengecualian. Lihat `docs/snapshot-support.md`.

Isi halaman diproses di proses terpisah dalam **sandbox Linux**: tanpa akses ke file,
jaringan, atau program lain. Jika sandbox tidak dapat dipasang, program menolak
berjalan. Ini berlaku untuk kedua program. `--no-sandbox` hanya ada di build debug. Ini masih eksperimental dan belum diaudit.

## Paket Linux (.deb)

Paket `.deb` untuk amd64 dan ARM64 dibangun oleh workflow **Package** dari tag
versi (misalnya `v0.1.0`) dan diterbitkan di halaman Releases GitHub:

```sh
sudo apt install ./aegis-browser_0.1.0_amd64.deb
```

Isinya binary `aegis-browser` (jendela), `aegis-snapshot`, entri menu desktop,
dan ikon. Dependensi runtime — termasuk yang dimuat program saat jalan —
dideklarasikan di paket, jadi `apt` memasangnya bersamaan. Unduhan dirilis
bersama berkas `SHA256SUMS`; verifikasi dengan `sha256sum -c SHA256SUMS`.

Membangun paket sendiri dari sumber:

```sh
cargo build --release -p aegis-desktop -p aegis-snapshot
packaging/linux/build-deb.sh   # menulis dist/aegis-browser_<versi>_<arsitektur>.deb
```

Membutuhkan `dpkg-deb` (paket `dpkg`) untuk merakitnya. Bila `dpkg-shlibdeps`
(paket `dpkg-dev`) tersedia, dependensi dihitung darinya; jika tidak, skrip
memakai tabel soname bawaan dan gagal bila ada soname yang belum dikenal.

## Arch Linux (PKGBUILD)

Untuk Arch Linux (termasuk Hyprland/Wayland), paketnya dibangun dari sumber:

```sh
git clone https://github.com/Indrawan007/Aegis-Browser.git
cd Aegis-Browser/packaging/arch
makepkg -si
```

Membutuhkan `base-devel`, `cargo`, dan `git` (makepkg memasangnya sebagai
makedepends). Dependensi runtime — `mesa`, `wayland`, `libxkbcommon`,
`libdecor` — dipasang pacman bersama paketnya; sesi X11 berjalan lewat
`libxkbcommon-x11` (optdepends). Di Hyprland jendela muncul dengan class
`aegis-desktop`, siap untuk window rules Anda sendiri.

Workflow **Package** juga membangun paket Arch ini di container Arch Linux
dan mengujinya — termasuk meluncurkan browser di Wayland headless — setiap
kali packaging berubah.

## Verifikasi

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --release -p aegis-page -p aegis-security -p aegis-snapshot
python3 scripts/check_deps.py
```

Harness fuzz ada di `fuzz/` (di-exclude dari workspace) dan membutuhkan
`cargo-fuzz`; target M3 `layout_paint` dan `image_decode` ditambahkan di samping target HTML/CSS/
style. Lihat `docs/html-support.md`, `docs/css-support.md`, dan
`docs/layout-paint-support.md`.
# Aegis-Browser
