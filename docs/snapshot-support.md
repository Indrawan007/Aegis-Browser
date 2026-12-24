# Dukungan `aegis-snapshot`

`apps/aegis-snapshot` mengambil satu halaman, menjalankan skripnya, dan menyimpan
hasil render sebagai PNG. Ini jalur end-to-end pertama yang menyatukan jaringan
ber-policy, JavaScript, dan renderer.

## Alur

1. Dokumen diambil lewat `BrowserNetwork`: policy privasi, cookie, dan redirect
   berlaku. Alamat akhir setelah redirect menjadi first party halaman.
2. Skrip (inline dan `src`) dijalankan setelah parsing selesai, yang `defer` dan
   `async` serta ES module paling akhir, lalu `DOMContentLoaded`, `load`, dan timer yang jatuh
   tempo dalam 1 detik waktu virtual. Skrip yang disisipkan skrip lain ikut diambil,
   dan permintaan `fetch` dan `XMLHttpRequest` dikirim satu per satu.
3. `<link rel="stylesheet">` yang berlaku diganti dengan elemen `<style>` di
   posisi yang sama, sehingga urutan cascade tetap benar.
4. Gambar PNG, JPEG, dan SVG dari `<img src>` diambil dan di-decode. Alamat yang sama hanya
   diambil sekali; yang gagal dilaporkan dan diganti kotak placeholder.
5. Style, layout, dan paint. Baru sesudah itu gambar dari CSS (`background-image` dan
   `mask-image`) diambil, hanya untuk elemen yang tampil. Alamat relatif mengacu ke
   stylesheet-nya.
6. Paint ulang, rasterisasi, lalu encoding PNG.

## Keamanan dan privasi

- Semua berjalan dalam **satu proses tanpa sandbox OS**. Sesuai
  `docs/security-policy.md`, program gagal tertutup. Hanya build debug yang
  menerima `--no-sandbox`, dan program menampilkan peringatan.
- Setiap request, termasuk skrip, stylesheet, dan gambar, melewati `aegis-privacy`.
- Pelacak umum diblokir di situs milik pihak lain, sebelum ada koneksi. Daftarnya ada
  di `crates/aegis-privacy/src/trackers.txt`; tambah lewat `--block`, kecualikan lewat
  `--allow`. Setiap permintaan yang diblokir dilaporkan, dan gambarnya tidak
  meninggalkan kotak placeholder.
- Profil hanya berada di memori. Cookie dan event privasi tidak disimpan ke disk.
- Karakter kontrol pada teks dari halaman dibuang sebelum dicetak ke terminal.

## Batas

- 64 skrip/stylesheet per halaman dan 60 detik total waktu jaringan.
- 256 file ES module per halaman.
- 64 permintaan `fetch` dan `XMLHttpRequest` per halaman, bersama-sama paling lama 15 detik dan 64 MiB.
- 128 gambar berbeda per halaman (alamat `data:` tidak dihitung), 10 MB per file, dan 32 juta pixel untuk semua
  gambar bersama-sama. Ukuran diperiksa sebelum memori pixel dialokasikan. SVG
  punya batas sendiri; lihat `docs/layout-paint-support.md`.
- PNG hasil maksimum 8192 px per sisi.

## Belum didukung

- Gambar GIF, WebP, `srcset`, dan `<picture>`.
- Aksara Ibrani, Korea, Thai, Hindi, dan lainnya (tampil sebagai kotak), serta
  font milik halaman (`@font-face`). Lihat bagian Font di
  `docs/layout-paint-support.md`.
- `@import`, atribut `media` pada `<style>`, dan `<base href>`.
- Ukuran elemen untuk skrip. Lihat `docs/js-webapi-support.md`.
- Encoding selain UTF-8.
- `--full-page` menata ulang halaman dengan viewport setinggi dokumen, sehingga
  media query tinggi mengikuti ukuran baru.
