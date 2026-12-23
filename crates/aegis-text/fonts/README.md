# Font bawaan Aegis

Arimo (sans-serif), Tinos (serif), dan Cousine (monospace). Lebar hurufnya sama
dengan Arial, Times New Roman, dan Courier New.

Karakter yang tidak ada di sana diambil dari Noto Sans Arabic, Noto Sans SC (Mandarin
dan Jepang), dan Noto Emoji (satu warna). Dua yang terakhir hanya punya satu bobot.

- **Lisensi:** SIL Open Font License 1.1, lihat `OFL.txt`. Distribusi program yang
  memuat font ini harus menyertakan file lisensi tersebut.
- **Asal:** repo `google/fonts`, dengan hash file yang dipatok di
  `scripts/build_fonts.py`.
- **Perubahan:** karakter dipangkas ke Latin, Yunani, Sirilik, tanda baca, dan simbol.
  Hinting serta tabel OpenType layout dihapus, kecuali tabel layout Noto Sans Arabic
  yang menyambungkan huruf. Arimo dan Noto Sans Arabic diambil dari font variabel pada
  bobot 400 dan 700, dan kedua font Noto lainnya pada bobot 400. Noto Sans SC
  dipangkas ke karakter GB 2312, Big5 tingkat pertama, dan JIS X 0208, ditambah kana
  dan bentuk lebar penuh.

Jangan mengedit file `.ttf` secara manual. Jalankan ulang skripnya, lalu perbarui
daftar SHA-256 berikut:

```
771d17a01837555bc0f8599852451a114ebd6d20575e8d7d5fbe693eba80bce4  Arimo-Regular.ttf
abaee9bdad554b20dafb7ffe8a0a762628d003a49ab183a47f10f87e4df30884  Arimo-Bold.ttf
33a3b7796209de260554768c6d4632128eb4c11f210f36ac1f13889abda7ef45  Arimo-Italic.ttf
c37f7e24da248aed733648ef744a73832624bd3a457a103707d4efa3088ddf2e  Arimo-BoldItalic.ttf
e4ed6acade08cf3d171e2be300eac3dad06a529231018adfbd291e60f68c2af7  Tinos-Regular.ttf
5af7fbcc8f32dee29f42ddb72b408323ce69fb570272c5ed74c9075d02c21012  Tinos-Bold.ttf
05a65c1c65961e3f57d0c4d0064e1efb3eb118fe4b7f2b682eb49bfa31f5763b  Tinos-Italic.ttf
c3697db7580b072d041c9af66e78b0aff98dc8bd2e9318c253894b1d6b6aee66  Tinos-BoldItalic.ttf
dbd6f197466660a12121a84a8d6efc8aec2e96f9d4d3f760450c24d6c9446c83  Cousine-Regular.ttf
9c25c16a0fb27337f1baa1641d1d4742b1c01ccea27399da006babec8bd58ff9  Cousine-Bold.ttf
bd14783b6f00cb7bf073130982c03caa91499e88cdf033ff35587f8340642a38  Cousine-Italic.ttf
548725e278f185aec6924ec043264ab3190dc27edda6e32732253b59f38cda2d  Cousine-BoldItalic.ttf
3b21eb698c61da2a01b1cdf1b3bfbcbe47eb6f8f220dc80674cd84571fc8873c  NotoSansSC-Regular.ttf
c98db16a67bba543f58d2a9376e509ec64dab65953b9411c091ceb4f663d2631  NotoEmoji-Regular.ttf
cafae62a9b91e0473c444a617ca168ad6eddef3f0dc93360634e0608c148e371  NotoSansArabic-Regular.ttf
0a7005157de0cb64b844cd0fbeb960c950293c9f3544c9607fcb05534b7d7f19  NotoSansArabic-Bold.ttf
```
