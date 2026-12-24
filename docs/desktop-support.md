# Dukungan `aegis-desktop`

`apps/aegis-desktop` adalah jendela browser eksperimental untuk membaca halaman web.

```sh
cargo run --release -p aegis-desktop -- [OPSI] [ALAMAT]
```

Opsi: `--block <domain>` dan `--allow <domain>` seperti di `aegis-snapshot`, dan
`--no-sandbox` yang hanya ada di build debug. Program membutuhkan Rust 1.95 atau lebih baru
untuk dibangun, serta X11 atau Wayland dengan OpenGL untuk dijalankan.

## Yang bisa dilakukan

- Bilah alamat. Tanpa `https://`, alamat dibuka lewat HTTPS, kecuali `localhost`,
  `127.0.0.1`, dan `[::1]`. Belum ada pencarian: teks berspasi ditolak.
- Kembali, maju, muat ulang, dan berhenti. Kembali mengingat posisi gulir, tetapi memuat
  halamannya dari jaringan lagi.
- Halaman tetap hidup setelah tampil: timer berjalan, `fetch` dan file yang diminta belakangan
  tetap dimuat, dan halaman digambar ulang bila skrip mengubahnya.
- Klik sampai ke skrip, jadi menu, tab di dalam halaman, dan tombol bereaksi. `<details>`
  membuka dan menutup, kotak centang dan pilihan radio berubah.
- Skrip bisa menggulir, pindah halaman, dan mengganti alamat (`history.pushState`). Kembali dan
  maju di dalam halaman yang sama tidak memuat ulang.
- Klik tautan `http` dan `https`, termasuk tautan ke bagian lain di halaman yang sama
  (`#bagian`). Alamat tujuan tampil di kiri bawah.
- Gulir dengan roda mouse, keyboard, atau bilah gulir. Roda juga menggulir kotak di dalam
  halaman.
- Mengubah ukuran jendela menata ulang halaman.
- Label "Not secure" untuk halaman `http`.
- Halaman kesalahan dengan tombol "Try again".

| Tombol | Fungsi |
|---|---|
| `Ctrl+L`, `Alt+D` | Ke bilah alamat |
| `Alt+←`, `Alt+→`, tombol samping mouse | Kembali, maju |
| `F5`, `Ctrl+R` | Muat ulang |
| `Esc` | Berhenti memuat, atau batal mengubah alamat |
| Panah, `PageUp`, `PageDown`, `Space`, `Shift+Space`, `Home`, `End` | Gulir |

## Cara kerja

- Jendela hanya menampilkan gambar dari halaman dan meneruskan masukan. Ia tidak mengurai
  isi halaman.
- Setiap halaman punya satu thread di program utama dan satu proses dalam sandbox, yang
  berakhir ketika halaman lain menggantikannya. Jendela tidak menunggu keduanya, jadi halaman
  yang macet tetap bisa ditinggalkan.
- Halaman lama tetap tampil sampai yang baru siap.
- Ukuran gambar dari proses halaman harus sama dengan ukuran yang diminta. Judul, alamat, dan
  pesan dari halaman dipotong dan dibersihkan dari karakter kontrol sebelum tampil.
- Halaman yang sedang diam tidak memakai prosesor. Yang skripnya sibuk beristirahat selama ia
  bekerja, jadi memakai paling banyak kira-kira separuh satu inti.
- Tanpa klik dari pengguna, halaman tidak bisa menambah riwayat (alamat barunya mengganti yang
  sekarang), tidak bisa menyela halaman yang sedang dimuat, dan berhenti setelah 20 kali pindah
  sendiri. Alamat yang diganti tanpa memuat ulang harus tetap di situs yang sama.
- Tautan selain `http` dan `https` tidak dibuka, dan tidak diteruskan ke program lain.
- Cookie berlaku untuk semua halaman sampai jendela ditutup. Tidak ada yang disimpan ke
  disk: cookie, riwayat, dan `localStorage` hilang bersama jendelanya. `localStorage` bahkan hanya
  berlaku selama satu halaman terbuka.

Aturan sandbox, pelacak, dan batas sumber daya sama dengan `docs/snapshot-support.md`.

## Belum didukung

- Mengetik atau memilih di dalam halaman, formulir, dan login. Tanda centang belum digambar.
- Menu yang terbuka saat penunjuk mouse di atasnya (`:hover`, `mouseover`), menyeret, dan klik
  kanan. Skrip hanya menerima klik, gulir, dan perubahan ukuran.
- Skrip yang membutuhkan letak atau ukuran elemen (`getBoundingClientRect`).
- Animasi dan transisi CSS.
- Tab, bookmark, unduhan, pencarian, zoom, memilih dan menyalin teks.
- Tampilan bertahap: halaman baru muncul setelah semuanya selesai dimuat. Halaman berat
  seperti detik.com butuh lebih dari 20 detik.
- `position: sticky`: elemennya ikut tergulir seperti elemen biasa.
- Layar dengan kepadatan tinggi: halaman digambar satu pixel per pixel CSS, lalu diperbesar.
- Pembaca layar.
