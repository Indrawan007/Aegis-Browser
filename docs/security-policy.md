# Aegis Security Policy

Status: initial, Phase 1 (M1). Dokumen ini mengikat kontribusi kode dan review.

## 1. Prinsip

- Semua konten web adalah input tidak tepercaya.
- Renderer tidak memiliki akses ambient ke filesystem, network, device, atau storage persisten.
- Browser process adalah satu-satunya penerbit capability dan policy decision point.
- Jika kontrol keamanan tidak tersedia, sistem gagal tertutup (fail closed).
- Tidak ada telemetry, analytics, atau remote configuration tersembunyi.

## 2. Unsafe Rust

- Workspace menetapkan `unsafe_code = "deny"`.
- Crate engine umum memakai `#![forbid(unsafe_code)]`.
- Pengecualian hanya untuk modul platform sandbox, shared memory/compositor, atau FFI yang disetujui melalui review.
- Setiap blok `unsafe` wajib memiliki komentar `SAFETY:` yang menjelaskan invariant, pemanggil, dan alasan keamanan.
- Perubahan pada blok `unsafe` memerlukan review kedua dan, bila relevan, test atau fuzz tambahan.

## 3. Dependency

- `Cargo.lock` di-commit.
- Dependency baru harus lolos `cargo-deny` (advisory, license, source) dan `cargo-audit`.
- Hindari dependency dengan maintenance rendah, riwayat advisory berulang, atau kebutuhan `unsafe` yang tidak jelas.
- Library eksternal hanya untuk fungsi pendukung non-diferensiasi (TLS, kriptografi, GPU, window, JavaScript runtime, text shaping).
- Versi dependency di-pin melalui workspace; wildcard dilarang.

## 4. IPC

- Semua pesan memakai tipe dari `aegis-ipc`. Byte mentah (body, pixel) hanya boleh mengikuti pesan bertipe
  lewat `Channel`, dengan batas ukuran per jenis pesan.
- Browser memeriksa ulang setiap permintaan renderer: policy, CORS, cookie, header, dan batas jumlah.
- Halaman tidak menyebut situsnya saat meminta cookie atau `localStorage`. Browser memakai alamat dokumen
  yang ia muat sendiri.
- Frame memiliki batas ukuran (`MAX_FRAME_BYTES`) dan panjang divalidasi sebelum decode.
- Identitas pengirim diambil dari channel, bukan dari field pesan; handshake memeriksa versi dan `renderer_id`/`site_instance`.
- Payload tidak boleh berisi path, pointer, atau file descriptor mentah.
- Proses halaman tetap tidak dipercaya setelah halaman tampil. Browser hanya menerima jawaban yang cocok
  dengan pertanyaannya dan gambar seukuran viewport, atau sebagian darinya yang seluruhnya berada di dalam
  gambar sebelumnya. Halaman hanya bisa mengganti alamat yang tampil dengan
  alamat dari origin yang sama; batas jumlah dan ukuran file berlaku per 10 detik. Test ada di `crates/aegis-page/tests/hostile.rs`.
- Formulir dari halaman hanya boleh punya tiga jenis isi yang dimiliki formulir HTML. Browser sendiri yang
  mengisi header `Origin` dari alamat halaman. Teks untuk papan klip hanya diterima sebagai jawaban atas
  permintaan salin dari pengguna.
- Pesan yang gagal validasi menutup channel dan dicatat sebagai security event lokal.

## 5. Sandbox

- Profil minimum: renderer tanpa network/profile FS; network tanpa profile FS; GPU tanpa network/profile FS.
- Implementasi sandbox berada di balik `aegis_security::SandboxEnforcer`. `LinuxSandbox` baru punya
  profil renderer; profil lain mengembalikan error. Caller tidak boleh mengabaikan error tersebut.
- Proses renderer menutup sandbox **sebelum** menerima konten web, lalu memeriksa bahwa membuka file dan
  memakai jaringan benar-benar ditolak. Jika tidak, browser tidak memuat apa pun.
- Filter seccomp adalah allowlist: syscall yang tidak terdaftar ditolak. Menambah syscall memerlukan alasan
  di kode dan test di `crates/aegis-security/tests/sandbox.rs`.
- Build release tidak boleh menyediakan opsi untuk menonaktifkan sandbox.
- Mode `--no-sandbox` hanya untuk debug dan harus menampilkan peringatan.
- Private Network Access: request yang dimulai halaman dari origin non-lokal
  (subresource, fetch/script, modul, termasuk navigasi top-level dan form yang
  dipicu halaman) tidak boleh terhubung ke alamat non-global
  (loopback, RFC1918, link-local, CGNAT, dokumentasi, dan range khusus lain,
  termasuk ejaan IPv4-mapped/NAT64/6to4-nya). Hanya navigasi yang dimulai UI
  tepercaya sendiri (alamat diketik/bookmark) dan halaman yang sudah lokal
  yang dikecualikan. Ditegakkan di lapisan resolve `aegis-network`
  (alamat yang diperiksa adalah alamat yang dihubungkan); `aegis-browser`
  memakai klien khusus dengan `allow_private_network = false` untuk lalu lintas
  halaman.

## 6. Logging dan data sensitif

- Jangan mencatat cookie, token, password, isi clipboard, query string, body response, atau isi storage.
- Error yang dikirim ke renderer memakai kode terstruktur, bukan detail internal atau path filesystem.
- Crash dump dan diagnostic bundle bersifat lokal; upload hanya opt-in eksplisit dengan preview dan sanitasi.

## 7. Review checklist

- [ ] Input tidak tepercaya divalidasi sebelum alokasi atau dipakai.
- [ ] Tidak ada `unsafe` baru tanpa `SAFETY:` dan review.
- [ ] Tidak ada capability baru tanpa batas origin/site dan expiry.
- [ ] API sensitif baru (device, notifikasi, dsb.) memeriksa permission tersimpan
      lewat `aegis-storage` dan menolak secara default. Permission manager sudah
      terhubung ke jalur produksi (panel situs, snapshot per origin, `host.decide`);
      eksposur API sensitif baru tetap butuh keputusan eksplisit per permission,
      batas origin/expiry yang jelas, dan test.
- [ ] Tidak ada koneksi jaringan baru tanpa dokumentasi di `docs/network-endpoints.md`.
- [ ] Tidak ada telemetry atau logging data sensitif.
- [ ] Test/fuzz untuk jalur baru ditambahkan.
