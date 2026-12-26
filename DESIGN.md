# Aegis Browser — UI/UX Design Specification

> **Fokus:** Elegan, Minimalis, & *Quiet Security*
> **Target Implementasi:** `apps/aegis-desktop` (`eframe` / `egui`, Wayland & X11)
> **Tanggal:** 26 Desember 2026

---

## 1. Filosofi Desain

Aegis Browser dibangun dengan prinsip privasi ketat, isolasi proses per tab (`aegis-page`), dan konsistensi anti-fingerprinting (`aegis-text` tanpa font sistem). Antarmuka harus mencerminkan karakter tersebut:

1. **Quiet Security (Keamanan yang Tenang)**
   Proteksi seperti pemblokiran tracker, Private Network Access, dan isolasi site berjalan di latar belakang tanpa banner berisik. Status keamanan hanya muncul saat relevan atau ketika pengguna membuka *Site Inspector*.
2. **Radical Minimalism (Minimalisme Fungsional)**
   Chrome browser menempati sesedikit mungkin ruang vertikal (~80px total untuk tab strip + toolbar). Setiap piksel yang bukan bagian dari navigasi inti dihilangkan.
3. **Typography & Whitespace First**
   Karena semua teks dirender menggunakan font bawaan `aegis-text::interface_fonts()`, kejelasan visual bertumpu pada skala tipografi yang tegas, kontras yang nyaman, dan ruang bernapas (*whitespace*), bukan dekorasi berat atau gradien.
4. **Honest Surface (Permukaan Jujur untuk `egui`)**
   Desain memanfaatkan kekuatan `egui::Painter` (bentuk geometris presisi, stroke vektor bersih, sudut membulat konsisten) tanpa efek blur kompleks atau shadow mahal yang rentan inkonsistensi di Wayland/X11.

---

## 2. Sistem Warna (Color Tokens)

Palet menghindari abu-abu mentah dan warna saturasi tinggi. Mode terang menggunakan nuansa *warm alabaster* agar nyaman dibaca lama; mode privat menggunakan *deep slate-indigo* yang tenang.

### 2.1 Mode Standar (Light — Default)

| Token | Hex | `Color32::from_rgb` | Penggunaan |
|---|---|---|---|
| `bg.strip` | `#ECECEF` | `(236, 236, 239)` | Latar belakang Tab Strip |
| `bg.toolbar` | `#F9F9FB` | `(249, 249, 251)` | Latar belakang Toolbar & Tab Aktif |
| `bg.surface` | `#FFFFFF` | `(255, 255, 255)` | Kanvas halaman, Popover, Library |
| `bg.input` | `#EFEFF3` | `(239, 239, 243)` | Pill Address Bar (idle) |
| `bg.input.focus` | `#FFFFFF` | `(255, 255, 255)` | Pill Address Bar (fokus) |
| `bg.hover` | `#E4E4E9` | `(228, 228, 233)` | Hover tab tidak aktif & tombol ikon |
| `border.subtle` | `#E0E0E6` | `(224, 224, 230)` | Garis pemisah 1px toolbar & popover |
| `border.focus` | `#3B66A8` | `(59, 102, 168)` | Ring fokus Address Bar (1.5px) |
| `text.primary` | `#18181B` | `(24, 24, 27)` | Hostname URL, judul tab aktif, heading |
| `text.secondary` | `#52525B` | `(82, 82, 91)` | Judul tab non-aktif, label form |
| `text.muted` | `#8A8A96` | `(138, 138, 150)` | Scheme `https://`, path URL, hint text |
| `accent.primary` | `#3465A4` | `(52, 101, 164)` | Indikator loading, aksi utama |
| `status.safe` | `#2E7D5B` | `(46, 125, 91)` | Ikon gembok / koneksi terenkripsi |
| `status.danger` | `#B83232` | `(184, 50, 50)` | Peringatan `Not secure`, aksi hapus data |
| `status.danger.bg` | `#FDF2F2` | `(253, 242, 242)` | Latar pill `Not secure` |

### 2.2 Mode Privat (Private Window)

Menggantikan warna strip ungu pekat sebelumnya dengan palet *Deep Slate Indigo* yang elegan:

| Token | Hex | `Color32::from_rgb` | Penggunaan |
|---|---|---|---|
| `private.strip` | `#1E1E2E` | `(30, 30, 46)` | Latar belakang Tab Strip privat |
| `private.toolbar` | `#27273A` | `(39, 39, 58)` | Toolbar & Tab Aktif privat |
| `private.input` | `#1A1A28` | `(26, 26, 40)` | Address Bar privat |
| `private.hover` | `#32324A` | `(50, 50, 74)` | Hover tab & tombol di mode privat |
| `private.text` | `#ECECF4` | `(236, 236, 244)` | Teks utama chrome privat |
| `private.muted` | `#9696AD` | `(150, 150, 173)` | Teks sekunder & path URL |
| `private.badge.bg` | `#3B365C` | `(59, 54, 92)` | Pill badge `Private` di kiri strip |

---

## 3. Tipografi & Geometri

Semua ukuran mengacu pada DPI logis `egui` (`points`) dengan font dari `aegis-text::interface_fonts()`.

### 3.1 Skala Tipografi

| Peran | Ukuran | Berat / Gaya | Penggunaan |
|---|---|---|---|
| `Display` | `20 pt` | Regular / Light | Wordmark *Aegis* di New Tab, judul Error |
| `Heading` | `15 pt` | Strong | Judul Site Panel, header Library |
| `Body` | `13 pt` | Regular | Address bar, item menu, baris History |
| `Tab` | `12.5 pt` | Regular | Judul tab di Tab Strip |
| `Caption` | `11.5 pt` | Regular | Status URL, jumlah tracker, shortcut |

### 3.2 Grid, Radius, & Stroke

- **Base Grid:** `4 pt` (spacing komponen kecil `4 pt`, padding standar `8 pt` / `12 pt`, margin popover `16 pt`).
- **Corner Radius:**
  - Tab aktif & hover: `6 pt` (sudut atas `nw/ne`, menyatu dengan toolbar).
  - Tombol ikon & item menu: `6 pt`.
  - Popover (Site Inspector & Menu): `8 pt`.
  - Address Bar & Badge: `999 pt` (full pill) atau `8 pt` (soft rounded rectangle). *Rekomendasi: `8 pt` untuk nuansa editorial yang rapi dan selaras dengan tab.*
- **Stroke Ikon:** `1.4 pt` (lebih halus dari `1.8 pt`, ujung bulat).

---

## 4. Arsitektur Layout & Chrome Browser

```
+-----------------------------------------------------------------------+
| [Private]  [ Tab 1 (Aktif)  x ]   [ Tab 2 ]   [ + ]                   |  <- 36 pt Tab Strip
+-----------------------------------------------------------------------+
|  <   >   R   |  [Lock] example.com/artikel/privasi          |   [=]   |  <- 44 pt Toolbar
+-----------------------------------------------------------------------+
|                                                                     | |
|                                                                     | |
|                         Page Viewport                               | |  <- CentralPanel
|                        (White Canvas)                               | |     (10 pt scrollbar)
|                                                                     | |
|  [ Status / Link Preview Pill ]                                     | |  <- Floating Pill (12 pt margin)
+-----------------------------------------------------------------------+
```

### 4.1 Tab Strip (`36 pt`)

- **Pemisah Minimalis:** Hilangkan garis pemisah vertikal yang kaku antar tab kecuali saat kedua tab berdampingan sama-sama non-aktif dan tidak di-hover (gunakan garis tipis `10 pt` di tengah vertikal dengan opacity rendah).
- **Tab Aktif:** Menyatu mulus dengan `bg.toolbar` (`CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }`), tanpa border atas.
- **Indikator Loading:** Lingkaran tipis berputar (*arc spinner* `1.5 pt`) di sisi kiri judul tab, menggantikan lingkaran statis.
- **Tombol Tutup (`×`):** Hanya muncul pada tab aktif atau saat pointer *hover* (jika lebar tab `> 88 pt`). Area klik `20x20 pt` dengan hover circle/rounded box lembut.
- **Private Badge:** Pill kecil `Private` (`11 pt`, padding `8x3 pt`) di ujung kiri strip, menjaga jarak `8 pt` sebelum tab pertama.

### 4.2 Toolbar & Omnibar (`44 pt`)

Urutan dari kiri ke kanan dengan `item_spacing = 4 pt`:

1. **Navigasi (`Back`, `Forward`, `Reload/Stop`):** Ukuran hit-target `30x30 pt`, tanpa border kotak saat idle (borderless/ghost button), latar `bg.hover` hanya saat pointer di atasnya. Tombol non-aktif menggunakan opacity rendah (`text.muted` 45%).
2. **Omnibar (Address Bar):** Mengisi sisa lebar horizontal secara fleksibel (*fluid width*), tinggi `30 pt`, sudut `8 pt`.
   - **Site Indicator (kiri di dalam bar):**
     - HTTPS aman: ikon gembok tipis `12 pt` warna `text.secondary` (atau `status.safe` saat di-hover).
     - HTTP tidak aman: pill ringkas `Not secure` dengan latar `status.danger.bg` dan teks `status.danger`.
     - Halaman lokal / kosong: ikon info tipis.
   - **URL Formatting (saat tidak fokus):**
     - Tampilkan `scheme://` dengan `text.muted` (atau sembunyikan `https://` saat idle, tampilkan penuh saat fokus/edit).
     - Tampilkan **host / domain** dengan `text.primary`.
     - Tampilkan **path, query, fragment** dengan `text.muted`.
   - **Saat Fokus (`Ctrl+L` / klik):** Tampilkan URL penuh, latar berubah menjadi `bg.input.focus` dengan stroke `1.5 pt` `border.focus`, seluruh teks otomatis terseleksi.
3. **Menu (`=` / 3 garis horizontal):** Ukuran `30x30 pt` di ujung kanan. Membuka popover ringkas (`220 pt` lebar) berisi:
   - *History* (`Ctrl+H`)
   - *Site Data* (`Ctrl+Shift+Delete`)
   - *New Private Window* (`Ctrl+Shift+N`)

---

## 5. Desain Komponen & State

### 5.1 New Tab / Empty State

Kanvas putih bersih (`bg.surface`) tanpa widget, berita, atau iklan:
- Tepat di tengah vertikal-horizontal (sedikit naik ~8% untuk keseimbangan optik):
  - Wordmark tipis: **Aegis** (`20 pt`, `text.primary`, letter-spacing lebar jika didukung, atau bobot ringan).
  - Subteks singkat: `Private by design. Type an address above.` (`13 pt`, `text.muted`).
- Kursor otomatis fokus ke Address Bar (`address_id`) saat tab baru dibuka sehingga pengguna langsung bisa mengetik tanpa klik tambahan.

### 5.2 Error State

Menggantikan pesan error mentah dengan kartu terpusat (*max-width: 440 pt*):
- Ikon vektor garis tipis (perisai/halaman terputus, `28 pt`, `text.muted`).
- Judul: **This page could not be opened** (`16 pt`, `text.primary`).
- Penjelasan error: `13 pt`, `text.secondary`, rata tengah, maks 3–4 baris.
- Tombol tunggal: **Try again** (pill/rounded button `8 pt`, latar `accent.primary`, teks putih).

### 5.3 Floating Status & Notice Pill

Saat ini notice/link preview berada di bar bawah. Ubah menjadi **Floating Pill** di sudut kiri bawah viewport (margin `10 pt` dari tepi):
- Latar `bg.toolbar`, border `1 pt` `border.subtle`, sudut `6 pt`, padding `8x4 pt`.
- Hanya muncul ketika ada *link hover* atau *notice* singkat (mis. batas 50 tab).
- Maksimal lebar 55% lebar viewport, teks terpotong rapi dengan elipsis (`short_text`).

### 5.4 Site Inspector Popover (`340 pt`)

Muncul tepat di bawah tombol Site Indicator saat diklik:
1. **Header:**
   - Hostname domain utama (`15 pt`, tebal, `text.primary`).
   - Status koneksi satu baris: mis. `Encrypted connection (HTTPS)` (`status.safe`) atau `Connection is not encrypted` (`status.danger`).
2. **Privasi & Izin (Switches):**
   - Baris bersih dengan jarak vertikal `8 pt`.
   - Ringkasan tracker yang diblokir: mis. `3 trackers blocked` (`text.secondary`), daftar host maksimal 5 item dengan font `11.5 pt` `text.muted`.
   - Izin yang ditolak ditampilkan sebagai chip/baris ringkas di bagian bawah grup ini.
3. **Data Tersimpan (Footer Zona Aman):**
   - Jika kosong: `No data stored by this site` (`text.muted`).
   - Jika ada data: ringkasan ukuran/cookie di kiri, tombol teks/outline **Delete…** di kanan.
   - **Konfirmasi 2-Langkah:** Klik pertama mengubah area menjadi `Sign out and delete site data?` dengan tombol **Cancel** (kiri) dan **Delete** berwarna `status.danger` (kanan) — mempertahankan proteksi anti-double-click yang sudah ada di `site.rs`.

### 5.5 Library View (History & Site Data)

Mengisi `CentralPanel` dengan kolom terpusat (*max-width: 760 pt*, padding atas `28 pt`):
- **Header:** Segmented switch pill antara **History** dan **Site Data** di kiri, kotak pencarian bersih (`Search…`) di kanan.
- **Daftar Item:** Baris tinggi `36 pt`, tanpa garis batas te diagnosis; hanya *subtle hover highlight* (`bg.hover` dengan opacity ringan, radius `6 pt`).
- **Kolom Baris:**
  - *History:* Judul/URL utama di kiri (`text.primary`), domain & waktu relatif di kanan (`text.muted`).
  - *Site Data:* Hostname di kiri, ringkasan penggunaan di tengah-kanan, tombol hapus per-site muncul jelas saat hover.
- **Aksi Global:** Tombol *Clear all…* diletakkan di header atas dengan konfirmasi eksplisit agar terpisah dari navigasi biasa.

### 5.6 Scrollbar & Dropdown List

- **Scrollbar:** Lebar total area `10 pt`. Track transparan; thumb selebar `4 pt` (melebar menjadi `6 pt` saat hover/drag) dengan sudut bulat penuh dan warna `text.muted` opacity 40%.
- **`<select>` Popup (`show_list`):** Sudut `8 pt`, border `1 pt` `border.subtle`, padding internal `4 pt`, item terpilih ditandai dengan latar `bg.hover` dan teks `text.primary`.

---

## 6. Ergonomi & Interaksi Keyboard

Desain mempertahankan fokus penuh ke halaman (`page_has_keys`) selama tidak ada dialog atau address bar yang aktif:

| Aksi | Shortcut | Perilaku UX |
|---|---|---|
| Fokus Address Bar | `Ctrl+L` / `Alt+D` | Fokus + seleksi semua teks + perluas URL penuh |
| Tab Baru | `Ctrl+T` | Buka tab di ujung kanan + fokus otomatis ke Address Bar |
| Tutup Tab | `Ctrl+W` | Tutup tab aktif; kembali ke tab `previous`/`opener` |
| Buka Ulang Tab | `Ctrl+Shift+T` | Pulihkan tab terakhir (hingga 20 tab) |
| Pindah Tab | `Ctrl+Tab` / `Ctrl+1..9` | Sorot & gulir otomatis tab strip jika di luar layar |
| Navigasi | `Alt+Left/Right`, `Ctrl+R`, `F5` | Back, Forward, Reload |
| Library | `Ctrl+H` / `Ctrl+Shift+Delete` | Toggle History / Site Data di `CentralPanel` |
| Window Privat | `Ctrl+Shift+N` | Luncurkan proses window baru dengan `--private` |

---

## 7. Peta Implementasi di `apps/aegis-desktop`

Perubahan dapat diterapkan secara bertahap tanpa menyentuh arsitektur sandbox `aegis-page`:

1. **`theme.rs` (baru — opsional):** Satukan semua color token (Light & Private) serta helper styling `egui::Style` (`CornerRadius`, `Stroke`, `Visuals`).
2. **`icons.rs`:** Perhalus ketebalan stroke (`1.4 pt`), tambah ikon *Shield* / *Spinner arc* untuk loading tab, dan perbarui padding hit-target tombol toolbar (`30x30 pt`, borderless idle).
3. **`window.rs`:** Perbarui tinggi strip (`36 pt`), warna palet Light/Private, badge `Private` berbentuk pill, dan transisi seamless tab aktif ke toolbar.
4. **`view.rs`:** Implementasikan *URL host highlighting* pada address bar, New Tab minimal wordmark, Error card dengan ikon garis tipis, Floating Status Pill di sudut bawah, dan scrollbar `10 pt`.
5. **`site.rs` & `library.rs`:** Rapikan spacing (`8 pt`/`16 pt`), batas lebar Library `760 pt`, dan konsistensi tombol konfirmasi destruktif.
