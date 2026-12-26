# Dukungan `aegis-desktop`

`apps/aegis-desktop` adalah jendela browser eksperimental untuk membaca halaman web.

```sh
cargo run --release -p aegis-desktop -- [OPSI] [ALAMAT]...
```

Setiap alamat dibuka di tab sendiri. Opsi: `--private` untuk jendela privat, `--profile <direktori>` untuk
menyimpan data di tempat lain, `--block <domain>` dan `--allow <domain>` seperti di
`aegis-snapshot`, dan `--no-sandbox` yang hanya ada di build debug. Program membutuhkan Rust 1.95 atau lebih baru
untuk dibangun, serta X11 atau Wayland dengan OpenGL untuk dijalankan.

Paket `.deb` Linux (amd64 dan ARM64) dibangun oleh `packaging/linux/build-deb.sh`
dan diterbitkan oleh workflow **Package** pada tag versi — lihat bagian
"Paket Linux (.deb)" di README. Paket yang sama bisa dibangun lokal setelah
`cargo build --release -p aegis-desktop -p aegis-snapshot`.

Paket Arch Linux (termasuk untuk Hyprland/Wayland) dibangun dari
`packaging/arch/PKGBUILD` dengan `makepkg -si` — lihat bagian
"Arch Linux (PKGBUILD)" di README.

## Yang bisa dilakukan

- Tab: buka, tutup, pindah, dan geser untuk mengubah urutan. `Ctrl`+klik atau klik tengah
  membuka tautan di tab baru tanpa berpindah ke sana. Tautan dengan `target="_blank"` dan
  `window.open` membuka tab yang langsung tampil. Tab yang ditutup bisa dibuka lagi (20
  terakhir) dengan riwayatnya; halamannya dimuat ulang. Menutup tab terakhir menutup jendela.
- Bilah alamat. Tanpa `https://`, alamat dibuka lewat HTTPS, kecuali `localhost`,
  `127.0.0.1`, dan `[::1]`. Belum ada pencarian: teks berspasi ditolak.
- Kembali, maju, muat ulang, dan berhenti. Kembali mengingat posisi gulir, tetapi memuat
  halamannya dari jaringan lagi.
- Halaman tetap hidup setelah tampil: timer berjalan, `fetch` dan file yang diminta belakangan
  tetap dimuat, dan halaman digambar ulang bila skrip mengubahnya.
- Gambar GIF dan WebP bergerak selama terlihat, paling cepat 25 gambar per detik. Gambar yang
  tergulir ke luar layar atau berada di tab lain berhenti. Hanya bagian yang bergerak yang
  digambar dan dikirim ulang oleh proses halaman; jendela tetap menggambar seluruh isinya, jadi
  tanpa kartu grafis prosesor bekerja keras.
- Klik sampai ke skrip, jadi menu, tab di dalam halaman, dan tombol bereaksi. `<details>`
  membuka dan menutup, kotak centang dan pilihan radio berubah.
- Skrip bisa menggulir, pindah halaman, dan mengganti alamat (`history.pushState`). Kembali dan
  maju di dalam halaman yang sama tidak memuat ulang.
- Klik tautan `http` dan `https`, termasuk tautan ke bagian lain di halaman yang sama
  (`#bagian`). Alamat tujuan tampil di kiri bawah.
- Mengetik di kolom teks, kata sandi, dan `<textarea>`: klik untuk menaruh kursor, pilih dengan
  `Shift` dan panah atau `Ctrl+A`, lalu salin, potong, dan tempel. `Tab` pindah ke kolom,
  tombol, atau tautan berikutnya. Skrip menerima semua peristiwanya, jadi saran pencarian bisa
  muncul saat mengetik.
- Kotak centang, pilihan radio, dan daftar pilihan (`<select>`), dengan mouse atau keyboard.
- Mengirim formulir lewat tombolnya atau `Enter`, dengan GET atau POST, termasuk pencarian dan
  login di situs sederhana. Aturan seperti `required` diperiksa dulu. **Untuk mencoba login,
  pakai akun percobaan saja**: browser ini belum diaudit.
- Gulir dengan roda mouse, keyboard, atau bilah gulir. Roda juga menggulir kotak di dalam
  halaman.
- Mengubah ukuran jendela menata ulang halaman.
- Cookie dan `localStorage` tetap ada setelah jendela ditutup, jadi login di situs sederhana bisa bertahan.
- Riwayat halaman yang dikunjungi (`Ctrl+H`): cari menurut judul atau alamat, buka lagi, atau
  hapus satu per satu.
- Data situs (`Ctrl+Shift+Delete`): lihat situs mana yang menyimpan sesuatu, lalu hapus satu
  situs atau semuanya. Yang dihapus: riwayat, cookie, data situs, dan pilihan untuknya.
- Jendela privat (`Ctrl+Shift+N`): tidak menulis apa pun ke disk dan tidak melihat data jendela
  biasa. Situs yang dikunjungi dan penyedia internet tetap bisa melihat kunjungannya.
- Panel situs dari awal bilah alamat: matikan JavaScript, cookie, atau pemblokiran pelacak untuk
  satu situs, dan lihat apa yang diminta dan disimpannya.
- Label "Not secure" untuk halaman `http`.
- Halaman kesalahan dengan tombol "Try again".

| Tombol | Fungsi |
|---|---|
| `Ctrl+T` | Tab baru |
| `Ctrl+W`, klik tengah pada tab | Tutup tab |
| `Ctrl+Shift+T` | Buka lagi tab yang terakhir ditutup |
| `Ctrl+Tab`, `Ctrl+PageDown` | Tab berikutnya |
| `Ctrl+Shift+Tab`, `Ctrl+PageUp` | Tab sebelumnya |
| `Ctrl+1` sampai `Ctrl+8`, `Ctrl+9` | Tab ke-1 sampai ke-8, tab terakhir |
| `Ctrl+H` | Riwayat |
| `Ctrl+Shift+Delete` | Data situs |
| `Ctrl+Shift+N` | Jendela privat baru |
| `Ctrl+L`, `Alt+D` | Ke bilah alamat |
| `Alt+←`, `Alt+→`, tombol samping mouse | Kembali, maju |
| `F5`, `Ctrl+R` | Muat ulang |
| `Esc` | Berhenti memuat, atau batal mengubah alamat |
| `Tab`, `Shift+Tab` | Ke isian berikutnya atau sebelumnya di halaman |
| `Enter`, `Space` | Menekan tombol atau tautan yang dipilih; di kolom teks `Enter` mengirim formulir |
| `Ctrl+A`, `Ctrl+C`, `Ctrl+X`, `Ctrl+V` | Pilih semua, salin, potong, tempel di kolom teks |
| Panah, `PageUp`, `PageDown`, `Space`, `Shift+Space`, `Home`, `End` | Gulir |

## Cara kerja

- Jendela hanya menampilkan gambar dari halaman dan meneruskan masukan. Ia tidak mengurai
  isi halaman.
- Setiap halaman punya satu thread di program utama dan satu proses dalam sandbox, yang
  berakhir ketika halaman lain menggantikannya. Jendela tidak menunggu keduanya, jadi halaman
  yang macet tetap bisa ditinggalkan.
- Setiap tab punya halaman, riwayat, dan proses sendiri. Halaman yang rusak atau macet hanya
  menghentikan tabnya, dan tidak dimuat ulang sendiri. Semua tab memakai cookie yang sama.
- Skrip di tab yang tidak terlihat bekerja paling banyak sekali per detik.
- Satu klik atau tombol membuka paling banyak satu tab, dan skrip tidak bisa membuka tab tanpa
  pengguna. Tab baru tidak bisa saling menjangkau dengan tab pembukanya. Paling banyak ada 50
  tab.
- Halaman lama tetap tampil sampai yang baru siap.
- Ukuran gambar dari proses halaman harus sama dengan ukuran yang diminta. Judul, alamat, dan
  pesan dari halaman dipotong dan dibersihkan dari karakter kontrol sebelum tampil.
- Halaman yang sedang diam tidak memakai prosesor. Yang skripnya sibuk beristirahat selama ia
  bekerja, jadi memakai paling banyak kira-kira separuh satu inti.
- Tanpa klik atau tombol dari pengguna, halaman tidak bisa menambah riwayat (alamat barunya mengganti yang
  sekarang), tidak bisa menyela halaman yang sedang dimuat, dan berhenti setelah 20 kali pindah
  sendiri. Alamat yang diganti tanpa memuat ulang harus tetap di situs yang sama.
- Tombol yang tidak dipakai jendela diteruskan ke halaman. Halaman tidak bisa membaca papan klip
  atau mengisinya sendiri: isinya hanya berpindah saat pengguna menekan `Ctrl+C`, `Ctrl+X`, atau
  `Ctrl+V`, dan kata sandi tidak bisa disalin.
- Daftar pilihan digambar oleh jendela, tetapi tidak pernah di luar area halaman.
- Formulir POST di halaman `https` tidak dikirim ke alamat `http`. Muat ulang tidak mengirim
  formulir lagi, tetapi membuka alamat hasilnya dengan GET.
- Tautan selain `http` dan `https` tidak dibuka, dan tidak diteruskan ke program lain.

Aturan sandbox, pelacak, dan batas sumber daya sama dengan `docs/snapshot-support.md`.

## Izin per situs

Tombol di awal bilah alamat (gembok untuk `https`, "Not secure" untuk `http`) membuka panel
situs: keadaan sambungannya, pelacak yang diblokir, izin yang ditolak, dan data yang disimpan.

- **JavaScript, cookie, dan pemblokiran pelacak** bisa diubah untuk setiap situs. Pilihan
  berlaku untuk seluruh situs (`id.wikipedia.org` dan `en.wikipedia.org` sama), langsung memuat
  ulang halaman, dan diingat sampai diubah lagi. Tab lain mengikutinya saat dimuat ulang.
  `http` dan `https` punya pilihan sendiri-sendiri, karena alamat `http` bisa dipalsukan.
- **Tanpa JavaScript**, skrip tidak dijalankan dan tidak diunduh, dan isi `<noscript>` tampil.
- **Tanpa cookie**, situs tidak menerima dan tidak bisa menyimpan cookie. `localStorage` hanya
  bertahan selama halamannya terbuka, dan `sessionStorage` selama tabnya terbuka. Data yang sudah
  ada tidak dihapus, hanya tidak dipakai.
- **Tanpa pemblokiran** ("Block trackers and ads" mati), pelacak dan iklan dimuat, tetapi
  tetap tanpa cookie.
- **"Delete…"** menghapus cookie dan data situs itu, bukan riwayat dan pilihannya. Kalau situsnya
  dihapus di halaman "Data of sites", pilihannya ikut terhapus.
- **Kamera, mikrofon, lokasi, notifikasi, dan papan klip** ditolak secara default per
  origin. Di panel situs pengguna dapat mengizinkannya (berlaku sampai dicabut, atau
  satu hari) atau mencabutnya; perubahan dibaca ulang sebelum interaksi halaman
  berikutnya, jadi pencabutan langsung berlaku tanpa muat ulang. Karena perangkatnya
  belum ada, izin yang diberikan dijawab "tidak tersedia", bukan berhasil. Halaman
  langsung diberi tahu saat ditolak, jadi tidak menunggu, dan panel menyebutkan apa
  yang diminta.
- Di jendela privat, pilihan hanya berlaku sampai jendelanya ditutup.

## Data yang disimpan

- Tempatnya `$XDG_DATA_HOME/aegis`, biasanya `~/.local/share/aegis`. Hanya akun Linux pemiliknya yang
  bisa membacanya, tetapi isinya **tidak dienkripsi**: program lain di akun yang sama bisa
  membacanya juga.
- Setiap alamat hanya sekali ada di riwayat, dengan waktu kunjungan terakhir. Yang lebih tua dari
  90 hari dihapus saat browser dibuka atau ditutup, dan paling banyak ada 20.000 alamat.
- Cookie tanpa masa berlaku hilang saat jendela ditutup, yang lain paling lama 400 hari, dan yang
  dibuat skrip paling lama 7 hari. `sessionStorage` berlaku selama tabnya terbuka.
- Data situs lain yang dimuat di dalam sebuah halaman terpisah dari datanya sendiri, jadi tidak
  bisa dipakai untuk mengikuti pengguna antar situs.
- Halaman tidak pernah membuka berkasnya. Ia meminta lewat program utama, yang menentukan sendiri
  data milik situs mana yang boleh dijangkau. Cookie `HttpOnly` tidak pernah sampai ke skrip.
- Data yang dihapus ditimpa di dalam berkasnya. Pada SSD, sisa lama di perangkatnya tidak bisa
  dijamin hilang.
- Halaman yang masih terbuka saat datanya dihapus bisa menyimpan data lagi.
- Hanya satu jendela biasa bisa memakai profil. Jendela privat boleh berapa saja.
- Berkas yang rusak disisihkan dan browser mulai tanpa data, dengan pemberitahuan. Berkas itu
  ikut terhapus oleh "Delete everything".

## Belum didukung

- Memilih file untuk dikirim, pemilih tanggal dan warna, `<datalist>`, memilih teks dengan mouse,
  membatalkan ketikan (`Ctrl+Z`), dan mengingat isi formulir. Teks dari program input (misalnya
  untuk huruf Jepang) baru terlihat setelah selesai dipilih.
- Menu yang terbuka saat penunjuk mouse di atasnya (`:hover`, `mouseover`), menyeret, dan klik
  kanan. Dari mouse, skrip hanya menerima klik dan gulir.
- Animasi dan transisi CSS, dan tombol untuk menghentikan gambar bergerak.
- Memindahkan tab ke jendela lain, menyematkan tab, ikon situs, dan membuka lagi tab setelah
  browser ditutup. Skrip tidak bisa tahu bahwa tabnya sedang tidak terlihat.
- Formulir POST dengan `target` tetap terbuka di tab yang sama.
- Pilihan untuk satu subdomain saja, atau untuk semua situs sekaligus. Panel tidak
  menyebutkan rincian sertifikat.
- Enkripsi data, mengubah masa simpan riwayat, dan menghapus data menurut waktu.
- Bookmark, unduhan, pencarian, zoom, memilih dan menyalin teks halaman.
- Tampilan bertahap: halaman baru muncul setelah semuanya selesai dimuat. Halaman berat
  seperti detik.com butuh lebih dari 20 detik.
- Layar dengan kepadatan tinggi: halaman digambar satu pixel per pixel CSS, lalu diperbesar.
- Pembaca layar.
