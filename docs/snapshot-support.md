# Dukungan `aegis-snapshot`

`apps/aegis-snapshot` mengambil satu halaman, menjalankan skripnya, dan menyimpan
hasil render sebagai PNG. Ini jalur end-to-end pertama yang menyatukan jaringan
ber-policy, JavaScript, dan renderer.

## Alur

1. Dokumen diambil lewat `BrowserNetwork`: policy privasi, cookie, dan redirect
   berlaku. Alamat akhir setelah redirect menjadi first party halaman.
2. Skrip klasik (inline dan `src`) dijalankan berurutan setelah parsing selesai,
   lalu `DOMContentLoaded` pada `document`, lalu timer yang jatuh tempo dalam
   1 detik waktu virtual.
3. `<link rel="stylesheet">` yang berlaku diganti dengan elemen `<style>` di
   posisi yang sama, sehingga urutan cascade tetap benar.
4. Style, layout, paint, rasterisasi, lalu encoding PNG.

## Keamanan dan privasi

- Semua berjalan dalam **satu proses tanpa sandbox OS**. Sesuai
  `docs/security-policy.md`, program gagal tertutup. Hanya build debug yang
  menerima `--no-sandbox`, dan program menampilkan peringatan.
- Setiap request, termasuk skrip dan stylesheet, melewati `aegis-privacy`.
- Daftar tracker bawaan kosong; isi lewat `--block`.
- Profil hanya berada di memori. Cookie dan event privasi tidak disimpan ke disk.
- Karakter kontrol pada teks dari halaman dibuang sebelum dicetak ke terminal.

## Batas

- 64 skrip/stylesheet per halaman, 60 detik total waktu jaringan, dan gambar
  maksimum 8192 px per sisi.

## Belum didukung

- Gambar (hanya kotak placeholder).
- Aksara di luar Latin, Yunani, dan Sirilik, serta emoji (tampil sebagai kotak), dan
  font milik halaman (`@font-face`). Lihat bagian Font di
  `docs/layout-paint-support.md`.
- Garis bawah tautan dan tata letak tabel.
- `@import`, `url()` di CSS, atribut `media` pada `<style>`, dan `<base href>`.
- `window.addEventListener`, event `load`, ES modules, `fetch`, dan
  `querySelector`. Skrip yang memakainya gagal dan dilaporkan sebagai peringatan.
- Encoding selain UTF-8.
- `--full-page` menata ulang halaman dengan viewport setinggi dokumen, sehingga
  media query tinggi mengikuti ukuran baru.
