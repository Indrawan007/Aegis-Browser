# Dukungan Layout, Paint, dan Renderer (M3)

Status: **Phase 3 (M3) — layout, display list, compositor, dan software
renderer**, crate `aegis-layout`, `aegis-compositor`, dan `aegis-renderer`.
Dokumen ini mencatat cakupan yang diimplementasikan, API publik, pendekatan
yang disederhanakan, dan batasan yang diketahui. Implementasi ini belum
mengklaim konformansi penuh CSS/HTML atau menggantikan pengujian WPT.

## 1. Batas crate dan dependency

- `aegis-layout` bergantung pada `aegis-core`, `aegis-dom`, dan `aegis-style`
  (dev-dependency test: `aegis-html`). Crate ini membangun `LayoutTree`
  terpisah dari DOM dan tidak melakukan I/O, jaringan, atau akses perangkat.
- `aegis-text` berisi font bundel, pengukuran, dan rasterisasi glyph. Crate ini
  tidak bergantung pada crate Aegis lain dan tidak membaca filesystem.
- `aegis-compositor` hanya bergantung pada `aegis-core` dan `aegis-text`. Crate ini tidak
  mengetahui DOM, CSS, atau layout; inputnya display list dan frame yang
  koordinatnya sudah dalam device-independent pixel.
- `aegis-renderer` mengorkestrasi `aegis-html`, `aegis-style`, `aegis-layout`,
  `aegis-text`, dan `aegis-compositor` (serta `aegis-core`/`aegis-css` untuk tipe
  pendukung). Renderer hanya bekerja pada dokumen in-memory dan tidak mengakses
  jaringan; pemanggil mengambil gambar dan stylesheet eksternal, lalu menyerahkan
  gambar lewat `load_image`, `Renderer::set_image`, dan `Renderer::set_style_image`. Decoding memakai crate
  `image` dengan hanya PNG, JPEG, WebP, dan GIF aktif. SVG digambar dengan crate `resvg` tanpa
  fitur bawaannya, yaitu tanpa teks, font sistem, dan gambar di dalam SVG.
- Semua crate memakai `#![forbid(unsafe_code)]`, edition 2024, dan tidak
  melakukan telemetry atau koneksi jaringan. Allowlist dependency diperiksa
  oleh `scripts/check_deps.py`.

## 2. API publik

### `aegis-layout`

- `LayoutEngine::new(Viewport)`, `with_config(LayoutConfig)`,
  `layout(&Document, &StyledDocument)`, `layout_with_images`
  (ukuran asli gambar lewat `ImageSizes`), dan
  `layout_document`/`layout_document_with_shaper`. Custom text measurement
  memakai trait `TextShaper`.
- `LayoutTree`: `boxes()`, `roots()`, `root()`, `get(LayoutBoxId)`,
  `box_for_node(NodeId)`, `document_height()`, `viewport_scroll()`,
  `scroll_offset(NodeId)`, `scroll_offsets()`.
- Scrolling: `scroll_to`/`scroll_by` untuk elemen scroll container dan
  `scroll_viewport_to`/`scroll_viewport_by` untuk viewport root. Offset
  di-clamp ke overflow yang tersedia dan disimpan terpisah dari geometri box.
- `LayoutBox`: border-box `rect`, `content_rect`, `margin`, `border`,
  `padding`, `children`, `text`, `baseline`, `scroll_width`, `scroll_height`,
  `scrollable_x`, `scrollable_y`. Metode bantu: `padding_box()`,
  `margin_box()`, `outer_width()`, `outer_height()`.
- `BoxKind`: `Block`, `InlineBlock`, `Flex`, `Grid`, `Table`, `TableRowGroup`,
  `TableRow`, `TableCell`, `Line`, `Inline`, `Text`, `Replaced`, `AnonymousBlock`.
  Elemen inline punya satu box `Inline` per baris, di dalam box `Line`. Pada sel
  dengan border yang digabung, `border_sources` menunjuk elemen asal tiap sisinya.
- `LayoutLimits`: `max_boxes`, `max_depth`, `max_text_fragments`,
  `max_inline_items` (default 250k box, depth 512, 1M fragmen, 1M inline
  item). Pelanggaran mengembalikan `LayoutError::LimitExceeded`.

### `aegis-compositor`

- `DisplayList` berisi `FillRect`, `Border(PaintBorder)`, `Text(TextPaint)`,
  `Image`, `PushClip`/`PopClip`, `PushTransform`/`PopTransform` (translasi
  dan skala axis-aligned), `PushOpacity`/`PopOpacity`, `Pattern` (gambar atau gradien yang
  diulang dalam satu area), `FillRound` dan `PushRoundClip` (kotak bersudut bulat),
  `Shadow`, dan `PushMask`/`PopMask`. `validate()` memeriksa
  keseimbangan stack (clip dan transform harus ditutup di dalam grup opacity atau mask
  yang sama), angka finite, batas item (1.000.000), nesting (2048 untuk clip dan
  transform, 64 untuk opacity dan mask bersama-sama), dan ukuran teks.
- `CompositorFrame` berisi ukuran, warna background, `Layer` (bounds, offset,
  display list), dan rect damage. Validasi membatasi ukuran frame, jumlah
  layer (4096), jumlah damage rect (100.000), serta item/teks.
- Codec biner `AEGISFR1`: `encode_frame`/`decode_frame` dengan batas ukuran
  input dan validasi hasil decode; input rusak/terpotong mengembalikan error.
- `SoftwareRasterizer` + `RasterImage`: rasterisasi RGBA8 deterministik untuk
  background, rect, border, clip, transform translasi/skala, teks
  anti-alias dari `aegis-text`, dan gambar. Batas raster 8192px per sisi dan
  64M pixel. Grup opacity digambar dalam potongan maksimum 1024x1024 pixel.
  `rasterize_with_images` menerima `ImageStore` berisi `ImageBitmap`;
  gambar yang tidak ada di sana digambar sebagai placeholder.

### `aegis-renderer`

- `Renderer`: `new(Viewport)`, `with_background`, `set_viewport`,
  `set_background`, `add_author_css`, `clear_author_css`, `load_html`,
  `load_document`, `set_image`, `document_mut`, `render`, `rasterize`, serta
  `scroll_to`/`scroll_by` dan `scroll_viewport_to`/`scroll_viewport_by`.
- `update_layout()` berhenti sebelum menggambar, untuk pertanyaan skrip tentang ukuran.
  `needs_layout()` memberi tahu apakah ada yang berubah, dan `layout_version()` naik setiap kali
  elemen bisa berpindah, termasuk karena gulir.
- `render()` mengembalikan `RenderUpdate { restyled, relaid_out, repainted }`.
  Dirty flag dari DOM digabung dengan dirty internal; style hanya dihitung
  ulang bila perlu, layout hanya bila style/ukuran berubah, dan paint hanya
  bila frame perlu dibangun ulang. Scroll hanya menandai paint.
- `missing_style_images()` menyebut gambar dari CSS yang dipakai layout terakhir tetapi
  belum diserahkan; `set_style_image` menyerahkannya tanpa layout ulang.
  `set_stylesheet_url` mencatat asal isi sebuah `<style>` untuk alamat relatif.
- `render_html(html, css, viewport)` adalah pintasan parse-style-layout-paint.
- `paint::{build_display_list, build_frame}` dapat dipanggil langsung untuk
  mengubah `LayoutTree` menjadi display list/frame.
- `Renderer` mengekstrak teks elemen `<style>` di dokumen dan menambahkannya
  sebagai author CSS setelah stylesheet yang diberikan lewat
  `add_author_css`. `MediaContext` diisi dari ukuran viewport saat ini.

## 3. Fitur layout yang didukung

### Box model (FR-LAYOUT-001)

- `width`/`height` dengan `auto`, `px`, persen, dan `calc()`; `margin` dan `padding`
  dengan `auto`/`px`/persen/`calc()`; border per sisi. Persentase margin/padding
  dihitung terhadap lebar containing block.
- `rect` adalah border box; `content_rect` sudah dikurangi border dan padding.
  `box-sizing: border-box` berlaku untuk semua ukuran eksplisit, batasnya, dan
  `flex-basis`; tabel memakainya secara bawaan.
- Margin horizontal `auto` pada block dengan lebar eksplisit membagi ruang
  tersisa dan mendukung centering, begitu juga block yang dipersempit
  `max-width` (`px`, persen, atau `none`). `min-width` mengalahkan `max-width`.
  `min-content`, `max-content`, dan `fit-content` berlaku untuk ketiganya; pada tinggi
  semuanya sama dengan `auto`, pada gambar dan tabel juga pada lebar.
- `min-height`/`max-height` berlaku untuk block, flex, grid, tabel (hanya minimum), dan
  gambar. Nilai persen hanya berlaku bila tinggi induknya pasti. Gambar yang dibatasi
  tingginya tetap menjaga rasio.
- Elemen `img` dan `svg` adalah replaced element. Rasio `svg` diambil dari
  `viewBox`; tanpa ukuran sama sekali, `svg` mengisi lebar induknya. Atribut `width`/`height` setara dengan
  CSS yang paling lemah; sisi yang tidak ditentukan mengikuti rasio aspek gambar,
  dan tanpa ukuran sama sekali dipakai ukuran aslinya. Selama gambar belum ada,
  rasio diambil dari kedua atribut itu, dan ukuran bawaannya 300x150.

### Block formatting (FR-LAYOUT-002)

- Block-level element disusun vertikal dalam containing block; lebar `auto`
  mengisi lebar tersedia setelah margin/border/padding.
- Margin vertikal yang bersentuhan di-collapse: antar-sibling, antara parent dan
  anak pertama/terakhirnya, serta melalui block kosong. Elemen root, flex/grid
  item, dan scroll container menahan margin anaknya di dalam.
- Anak inline dibungkus run line box. Whitespace di antara block tidak
  menghasilkan baris.
- `position: relative` menggeser box beserta subtree setelah layout normal
  tanpa memengaruhi posisi flow berikutnya. `position: sticky` saat ini
  diperlakukan seperti `relative` (belum ada perilaku menempel saat scroll).
- `position: absolute` dan `fixed` dikeluarkan dari flow. Absolute diposisikan
  terhadap ancestor positioned terdekat (padding box) atau viewport; fixed
  terhadap viewport dan menjadi root terpisah sehingga tidak ikut tergeser
  scroll viewport. `left`/`right`/`top`/`bottom` dengan `px`/persen
  didukung, termasuk `width`/`height: auto` saat kedua sisi ditentukan.
  Jika kedua sisi `auto`, elemen berada di tempat yang akan ia dapat tanpa
  `position` (static position): di bawah isi sebelumnya untuk block, di dalam
  baris untuk elemen inline, dan menurut perataan container untuk anak flex/grid.
  Builder hanya mencatat tempat itu; box-nya disusun paling akhir
  (`builder/out_of_flow.rs`).
- `transform` dan `translate` menggeser box beserta subtree setelah layout, dengan
  persentase terhadap ukuran box itu sendiri. Elemen itu juga menjadi containing block
  untuk isi `absolute` dan `fixed`. Putaran, skala, dan `skew` tidak berpengaruh.
- `overflow: auto|scroll|hidden` membentuk scroll container; overflow yang
  terlihat dihitung dari descendant dan dipakai untuk clamp scroll. `visible`
  tidak dapat di-scroll.

### Float

- `float` mengeluarkan box dari flow dan meletakkannya di tepi kiri atau kanan. Baris
  teks sesudahnya memendek di sampingnya; kata yang tidak muat turun ke bawahnya.
  Tanpa `width`, lebarnya mengikuti isi. Float yang muncul di tengah baris berada di
  samping baris itu bila muat, atau di bawahnya.
- `clear` pada block, float, dan `<br>` turun ke bawah float.
- Tabel, gambar block, flex, grid, `flow-root`, dan block dengan `overflow` selain
  `visible` berdiri di samping float, atau di bawahnya bila tidak muat. Box itu, sel
  tabel, `inline-block`, serta float sendiri juga mencakup float di dalamnya. Block
  biasa tidak bertambah tinggi karena float, kecuali memakai clearfix (`::after`).
- Float digambar di atas background block dan di bawah teks.
- Ruang untuk sebuah baris dihitung dari `line-height` block-nya. Baris yang menjadi
  lebih tinggi, misalnya karena gambar, tidak diperiksa lagi terhadap float di
  bawahnya. `shape-outside` belum didukung.

### Bentuk kotak (`aspect-ratio`)

- Sisi yang `auto` mengikuti sisi lainnya: tinggi dari lebar, atau lebar dari tinggi yang
  pasti. Berlaku untuk block, float, `inline-block`, item flex dan grid, serta elemen
  absolute/fixed, tetapi tidak untuk tabel dan isian formulir.
- Rasio mencakup padding dan border menurut `box-sizing`; dengan `auto` selalu hanya isinya.
- Kotak tetap memanjang bila isinya lebih tinggi, kecuali `overflow` bukan `visible` atau
  `min-height` diberi nilai.
- Untuk gambar, `auto` mendahulukan bentuk gambarnya sendiri; rasio tanpa `auto` menggantinya.
- Item grid berbentuk tidak diregangkan setinggi barisnya. `max-height` dan `min-height`
  hanya mengubah tinggi, bukan lebar yang mengikuti container.
- Elemen absolute/fixed di antara dua offset: margin `auto` berbagi sisa ruang di kedua arah,
  dan gambar tanpa ukuran tetap memakai ukurannya sendiri.

### Inline formatting (FR-LAYOUT-003)

- Kotak di dalam baris (gambar, `inline-block`, isian formulir) berdiri di garis dasar teks, atau
  mengikuti `vertical-align` `top`, `middle`, dan `bottom`.
- Isian formulir digambar sendiri: teks dengan kursor dan pilihannya, `placeholder`, titik-titik
  kata sandi, kotak centang, radio, dan `<select>`. Ukurannya mengikuti `size`, `cols`, dan
  `rows`. Teks yang lebih panjang dari kolomnya tergulir mengikuti kursor. `<select>` yang
  menampilkan beberapa pilihan (`multiple`, `size`) digambar sebagai daftar biasa.
- Text dipecah menjadi kata; spasi beruntun/leading/trailing di-collapse.
  `white-space` mendukung `normal`, `nowrap`, `pre`, `pre-wrap`, `pre-line`, dan
  `break-spaces` (sama dengan `pre-wrap`). Tab berhenti tiap 8 karakter spasi.
  `<wbr>` dan `<nobr>` didukung. Potongan kata di dalam elemen berbeda tanpa spasi di
  antaranya berpindah baris bersama-sama.
  Teks Mandarin, Jepang, dan Korea serta emoji boleh terpotong di antara karakter,
  tetapi tanda baca tidak berpindah sendirian ke baris lain (sebagian dari UAX #14;
  `word-break` dan `line-break` belum didukung).
  Kata yang melebihi lebar baris dipecah per karakter. `<br>` memaksa baris
  baru. `text-align` diterapkan pada fragmen baris; `justify` sama dengan `start`.
- Teks dua arah diurutkan per baris dengan algoritma bidirectional Unicode (UAX #9,
  crate `unicode-bidi`), termasuk `direction`, `unicode-bidi`, dan atribut `dir`.
  Setiap kotak teks hanya punya satu arah (`LayoutBox::rtl`), dan anak-anak kotak
  baris berurutan seperti di layar. Elemen inline bisa terbagi menjadi beberapa
  kotak pada satu baris.
- Huruf Arab tetap tersambung melewati batas elemen inline (mis. tautan di tengah
  kata), kecuali bila elemen itu punya tepi atau arah sendiri. Kata yang lebih
  lebar dari barisnya terpotong tanpa menjaga sambungan.
- Dengan `direction: rtl`, sisi kanan menjadi awal untuk baris, block yang lebih
  sempit dari induknya, penanda daftar, kolom tabel, serta flexbox dan grid. Overflow
  ke kiri belum bisa di-scroll.
- `display: inline` dan `display: contents` di-flatten ke run inline induk.
  Margin, border, dan padding horizontal elemen inline menempati ruang: sisi kiri
  pada bagian pertama dan sisi kanan pada bagian terakhir bila elemen terpotong
  baris. Sisi vertikalnya digambar tetapi tidak menambah tinggi baris. Setiap elemen inline
  yang punya isi atau sisi mendapat box `Inline`.
  `inline-block`, `inline-flex`, `inline-grid`, `inline-table`, replaced inline
  (`img`), dan elemen `inline` yang diposisikan absolute/fixed menjadi atomic
  box pada line box.
- Baseline teks memakai `TextShaper`. Atomic box pada baris saat ini
  diletakkan dengan aproksimasi alignment bawah terhadap baseline gabungan;
  `vertical-align` baru berlaku pada sel tabel.
- Offset `position: relative` pada elemen inline belum diterapkan. Block di dalam
  elemen inline diperlakukan seperti `inline-block`, bukan memecah elemen itu.

### Flexbox (FR-LAYOUT-004)

- `flex-direction` row/row-reverse/column/column-reverse, `flex-wrap`
  nowrap/wrap/wrap-reverse, `order`, `flex-grow`, `flex-shrink`,
  `flex-basis` (`auto`, `content`, `px`, persen, `calc()`), `justify-content`
  (flex-start/end/center/space-between/space-around/space-evenly, left/right),
  `align-items`/`align-self` (stretch/flex-start/end/center, plus start),
  serta `row-gap`/`column-gap`.
- Anak teks langsung (bukan whitespace) menjadi anonymous flex item.
- Grow/shrink mengikuti spesifikasi: item yang mencapai batasnya (`min-*`/`max-*`)
  menyerahkan sisa ruang ke item lain, dan item tanpa `min-width` tidak menyusut di
  bawah lebar isinya (kecuali `overflow` bukan `visible`).
- Tinggi item berasal dari layout sungguhan yang hasilnya dibuang, bukan perkiraan.
  Jumlah box untuk pengukuran dibatasi 32 kali `max_boxes`.
- `align-content` belum ada.

### Grid dasar (FR-LAYOUT-005)

- `display: grid`/`inline-grid` dengan `grid-template-columns` dan
  `grid-template-rows` berisi track `px`, persen, `calc()`, `fr`, `auto`,
  `min-content`, dan `max-content`; `grid-auto-flow: row|column` (varian
  dense diperlakukan seperti non-dense), `row-gap`/`column-gap`,
  `align-items`/`align-self` untuk arah block, serta auto-stretch item.
- Penempatan item otomatis berurutan sesuai `grid-auto-flow`. Kolom `auto`
  berada di antara lebar minimum dan lebar ideal isinya, dan kolom `fr` tidak lebih
  sempit dari isinya. Saat container punya tinggi definite, sisa
  ruang dibagi ke baris auto. Anak teks langsung menjadi anonymous grid item.
- Belum ada penempatan eksplisit (`grid-row`/`grid-column`), named lines,
  `grid-template-areas`, `repeat()`, `minmax()`, `justify-items`, atau
  `align-content`/`justify-content` grid.

### Tabel

- Lebar kolom mengikuti isi: tiap kolom mendapat minimal kata terpanjangnya, lalu
  ruang dibagi menurut lebar persen, lebar tetap, dan lebar ideal isi. Tabel tanpa
  `width` hanya selebar isinya dan tidak pernah lebih sempit dari isi minimumnya.
- `colspan`, `rowspan` (0 berarti sampai akhir grup), `<caption>` di atas tabel,
  `<col>`/`<colgroup>`, `thead` di awal dan `tfoot` di akhir. Isi yang salah tempat
  dibungkus sel anonim. Batas 1000 kolom.
- `vertical-align` `top`, `middle`, `bottom`, dan `baseline` pada sel;
  `border-spacing` serta `border-collapse`. Border yang digabung mengikuti aturan
  konflik CSS, tetapi satu garis sepenuhnya menjadi milik sel atas atau kiri, bukan
  dibagi dua. Lebih dari 1.000.000 slot, border tidak digabung.
- Belum ada `table-layout: fixed`, `caption-side`, `empty-cells`, dan tinggi persen
  pada sel atau baris.

### Daftar

- `display: list-item` diberi penanda di kiri baris pertama menurut
  `list-style-type`: `disc`, `circle`, `square`, `decimal`, `lower-alpha`/
  `upper-alpha`, `lower-roman`/`upper-roman`, dan `none`. Nama lain memakai angka.
- `<ol start>`, `<ol reversed>`, `<li value>`, dan atribut `type` didukung.
  Penanda selalu di luar kotak; `list-style-position: inside`, `list-style-image`,
  dan `::marker` belum didukung.

### Text measurement (FR-LAYOUT-006)

- `TextShaper` memisahkan pengukuran teks dari layout baris/box. Renderer memakai
  `FontShaper`, yang mengukur teks dengan font yang sama dengan yang digambar.
  `line-height` diterapkan dengan half-leading, sehingga teks berada di tengah
  baris.
- `SimpleTextShaper` tetap menjadi default `aegis-layout` untuk test geometri:
  advance ASCII `0.6 * font-size`, tab `2.4 * font-size`, karakter non-ASCII
  `1.0 * font-size`; ascent `0.8 * font-size`, descent `0.2 * font-size`;
  `line-height` normal `1.2 * font-size` (dibatasi minimal `font-size`).

### Font (`aegis-text`)

- Font dibundel di dalam program: Arimo (sans-serif), Tinos (serif), dan Cousine
  (monospace), masing-masing regular, bold, italic, dan bold italic. Lebar hurufnya
  sama dengan Arial, Times New Roman, dan Courier New. Asal, lisensi, dan cara
  membuat ulang ada di `crates/aegis-text/fonts/README.md`.
- Font sistem tidak pernah dibaca, sehingga daftar font terpasang tidak dapat dipakai
  untuk fingerprinting dan hasil render sama di setiap mesin.
- Nama generik dan nama font umum (mis. Arial, Georgia, Consolas) dipetakan ke tiga
  keluarga itu. Nama lain dilewati; daftar tanpa nama yang dikenal memakai serif.
- Hanya ada bobot 400 dan 700; `font-weight` di atas 500 memakai bold.
- Cakupan: Latin (termasuk aksen dan Vietnam), Yunani, Sirilik, tanda baca, dan
  simbol umum pada ketiga keluarga; Mandarin sederhana dan tradisional yang umum
  serta Jepang dari Noto Sans SC; aksara Arab (termasuk Persia dan Urdu) dari Noto
  Sans Arabic, bobot 400 dan 700; emoji satu warna dari Noto Emoji. Font Noto dipakai
  per karakter bila keluarga yang dipilih tidak memilikinya. Karakter lain tampil
  sebagai kotak: antara lain Ibrani, Korea, Thai, Hindi, dan hanzi langka.
- Huruf Arab dibentuk dengan crate `harfrust` (`Typeface::shape`): bentuknya
  mengikuti posisi dalam kata, dan harakat menempel pada hurufnya. Hanya ada satu
  gaya Arab; `serif` dan `monospace` memakainya juga, dan teks miring tetap tegak.
- Font Mandarin hanya punya satu bobot. Teks tebal digambar dengan garis yang
  dilebarkan; teks miring tetap tegak. Atribut `lang` tidak memilih bentuk huruf,
  sehingga sebagian kanji dan huruf tradisional memakai bentuk Mandarin daratan.
- Emoji gabungan (keluarga, profesi) tampil sebagai bagian-bagiannya, bendera sebagai
  dua huruf, dan warna kulit diabaikan.
- Di luar aksara Arab belum ada kerning, ligatur, atau shaping. `@font-face` juga
  belum ada. Font di
  atas 2048 px tidak digambar.
- `text-decoration` mendukung `underline` dan `line-through`, dengan posisi dan
  tebal dari font. Gaya, warna, dan tebal khusus serta `overline` diabaikan.

### Scrolling dan layout invalidation (FR-LAYOUT-007, FR-LAYOUT-008)

- `LayoutTree` menyimpan scroll offset per `NodeId` dan `viewport_scroll`
  secara terpisah dari geometri. Scrolling hanya mengubah offset; renderer
  menandai `DirtyFlags::PAINT` dan paint menerapkan clip+translasi sehingga
  tidak perlu relayout.
- Scroll offset dipertahankan saat relayout oleh renderer dan di-clamp ke
  batas baru. Fixed root tidak ikut translasi scroll viewport.
- Mutasi DOM menandai dirty flag; `Renderer::render` memilih tahap yang
  dijalankan dan melaporkan `RenderUpdate`. Saat ini style/layout dibangun
  ulang untuk keseluruhan dokumen saat tahap itu terpicu (belum ada restyle
  atau relayout subtree parsial), tetapi scrolling dan perubahan background
  tidak memicu style/layout.

### Paint, compositor, dan rasterisasi

- Paint menggambar warna dan gambar latar, border per sisi, teks beserta garis bawah
  dan coretnya, dan gambar `img`; background root (atau `<body>`) mengisi seluruh
  viewport. Clipping overflow dan translasi scroll diterapkan lewat
  display list. Belum ada layerisasi kompleks; renderer saat ini menghasilkan satu layer frame.
- `border-radius` membulatkan latar, border, bayangan, gambar `<img>`, bingkai fokus, dan
  potongan `overflow`; penunjuk mouse tidak menemukan bagian di luar sudut. Elemen inline yang
  terbagi atas beberapa baris hanya bulat di kedua ujungnya. Mask tidak ikut dibulatkan, dan
  tabel dengan `border-collapse: collapse` selalu bersudut siku. Setelah 32 potongan bulat
  bersarang, potongan berikutnya bersudut siku.
- `box-shadow` digambar di luar kotak (tidak di belakangnya) atau di dalam border dengan
  `inset`. Baris tabel tidak memiliki bayangan. Garis putus-putus dan titik pada border bulat
  dihitung menurut sisi, sehingga jaraknya berbeda di sudut.
- Gambar latar mendukung beberapa lapis, posisi, ukuran, pengulangan (termasuk
  `space` dan `round`), serta `origin` dan `clip`. SVG digambar pada ukuran tampilnya.
  Gambar yang gagal dimuat tidak meninggalkan placeholder.
- `object-fit` (`fill`, `contain`, `cover`, `none`, `scale-down`) dan `object-position` menempatkan
  gambar `<img>` di dalam kotaknya; bagian yang keluar dipotong. Elemen `<svg>` dan gambar yang
  belum dimuat selalu mengisi kotaknya. File SVG selalu mempertahankan bentuknya, juga dengan
  `fill` dan `preserveAspectRatio="none"`.
- `mask-image` memotong elemen beserta isinya: yang tersisa hanya bagian di belakang
  pixel mask yang tidak transparan. Selama gambarnya belum ada, elemen tidak tampil.
- Urutan tumpukan mengikuti stacking context: `z-index` negatif, isi biasa, lalu elemen
  yang diposisikan menurut `z-index` dan urutan dokumen. `opacity`, `transform`, mask,
  `fixed`, `sticky`, dan `z-index` pada item flex/grid juga membentuknya. `z-index` pada
  elemen inline belum mengubah urutan elemen itu sendiri. Box absolute yang containing
  block-nya berada di luar induk ber-`opacity` ikut tumpukan containing block itu.
- `visibility: hidden` menyembunyikan elemen tanpa mengubah layout; anak yang
  `visible` tetap tampil.
- `SoftwareRasterizer` memakai blend source-over dengan coverage untuk tepi
  fractional, coverage glyph dengan posisi horizontal subpixel (1/4 px) dan
  baseline dibulatkan ke pixel. Tepi gambar dibulatkan ke pixel; gambar yang
  diperkecil diambil dari versi setengah ukurannya, lalu diinterpolasi bilinear.
  Belum ada backend GPU/wgpu pada milestone ini; software rasterizer adalah fallback deterministik yang dapat diuji.
- `opacity` berlaku pada elemen beserta isinya sebagai satu grup. Box absolute/fixed
  yang digambar di luar induknya memakai opacity induk itu, tetapi dicampur sebagai
  grup terpisah, sehingga bagian yang bertumpuk tampak lebih pekat. Di atas 64 grup
  bersarang, opacity dan mask diabaikan.
- Frame dapat di-encode/decode dengan format `AEGISFR1`; decoder membatasi
  alokasi berdasarkan ukuran input dan memvalidasi ulang frame.

### SVG

- File SVG dari `<img>` dan elemen `<svg>` di halaman digambar pada ukuran tampilnya,
  sehingga tetap tajam. File `.svgz` dan teks di dalam SVG belum didukung.
- SVG tidak pernah memuat file, alamat, atau gambar lain, dan skripnya tidak jalan.
- CSS halaman tidak berlaku di dalam `<svg>`, kecuali `color` elemen `<svg>` (untuk
  `currentColor`) dan `display: none`. Atribut, `style`, dan `<style>` di dalam SVG
  itu sendiri berlaku. `foreignObject` dan referensi ke `<svg>` lain dilewati.
- Batas per gambar: sumber 2 MB, 500.000 elemen setelah semua referensi (`<use>`,
  pattern, mask, dan sejenisnya) dihitung ulang tiap kali dipakai, kedalaman 128
  elemen atau 2048 lewat referensi, 8192 px per sisi, dan 128M pixel untuk layer
  sementara. Referensi melingkar ditolak. Seluruh SVG di halaman berbagi 16M pixel.
  Waktu menggambar tidak dibatasi.

## 4. Batasan dan deviasi yang diketahui

- Belum ada `tab-size`, `overflow-wrap`, `text-overflow`,
  `vertical-align` untuk teks dan dengan panjang, putaran dan skala `transform`,
  pseudo-element, atau animasi/transition.
- Static position untuk `fixed` dihitung terhadap dokumen tanpa scroll, dan tidak
  mengikuti pergeseran `position: relative` pada elemen inline di sekitarnya.
- Margin persen yang di-collapse melalui parent dihitung terhadap lebar container
  luar, bukan parent itu sendiri.
- Gambar hanya PNG, JPEG, WebP, GIF, dan SVG: belum ada AVIF, `srcset`,
  `<picture>`, atau teks `alt`. Profil warna diabaikan.
- PNG bergerak (APNG) dan animasi di dalam SVG hanya tampil sebagai gambar diam.
- Absolute/fixed di dalam flex/grid tidak memengaruhi track; namun karena
  layout parent sudah selesai saat out-of-flow diproses, kontribusinya ke
  scroll overflow dihitung melalui refresh metrik akhir.
- Persentase tinggi dan gap vertikal hanya di-resolve saat tinggi containing
  block definite; jika tidak, nilainya diperlakukan sebagai nol/auto.
- Renderer sendiri tidak memuat stylesheet eksternal (`<link>`), dan belum ada
  `<style media>`/`disabled`, shadow DOM, atau JavaScript.
- Node DOM yang di-mutasi setelah layout perlu memanggil `Renderer::render`
  lagi; API ini tidak menjalankan event loop atau scheduling frame sendiri.

### Gambar bergerak

- `Animation` membuka file GIF atau WebP dan men-decode satu frame setiap kali, sehingga
  animasi panjang tidak memakan memori lebih banyak daripada yang pendek. Batasnya 4 juta
  pixel per gambar; gambar yang lebih besar, dan WebP yang punya orientasi, tetap diam.
- Durasi 10 ms atau kurang menjadi 100 ms, seperti di browser lain. File yang rusak di
  tengah berhenti di frame terakhir yang utuh.
- Gambar di dalam file WebP yang lebih besar dari ukuran yang dinyatakan file itu ditolak
  sebelum di-decode, karena decoder baru membandingkannya sesudah memori dialokasikan.
- `Renderer::visible_bitmaps` memberi tahu gambar mana yang tampak dan di mana.
  `Renderer::rasterize_part` hanya menggambar bagian itu, tanpa style atau layout baru.

## 5. Verifikasi

- `crates/aegis-layout/tests/layout.rs`: box model, auto margin centering,
  margin collapse, `max-width`, `min-height`/`max-height`, `box-sizing`, `calc()`,
  `white-space`, tabel, penanda daftar, ukuran gambar dan SVG, box elemen inline, inline wrapping/overlong split, `<br>` dan `text-align`,
  inline-block flow, flex grow/column/wrap/anonymous text, grid px/fr/auto/
  gap/align, positioning relatif/absolute/fixed, `transform`, overflow dan scroll clamp,
  viewport scroll, text metrics, resource limit, malformed HTML/CSS smoke,
  dan whitespace intrinsic sizing.
- `crates/aegis-compositor/tests/compositor.rs`: blend coverage, display-list
  validasi/bounds, frame encode/decode roundtrip, mutasi byte malformed,
  raster pixel/clip/offset, anti-alias tepi fractional, border/teks/gambar, skala gambar, pola gambar, mask, grup opacity,
  serta penolakan frame oversized.
- `crates/aegis-text/tests/text.rs`: pemetaan keluarga, metrik, cakupan karakter,
  font cadangan dan tebal buatan, bentuk dan posisi glyph, karakter tak terlihat, serta batas ukuran.
- `crates/aegis-renderer/tests/renderer.rs`: pipeline end-to-end, ekstraksi
  `<style>` dan media query viewport, invalidasi DOM bertahap, scroll
  viewport/container tanpa relayout, scroll offset bertahan setelah relayout,
  malformed HTML/CSS, garis dekorasi teks, latar dan border tabel, background kanvas, gambar latar, mask, urutan tumpukan, `visibility`, opacity, decoding gambar
  beserta batasnya, SVG termasuk yang dibuat untuk menghabiskan memori, dan golden layout/pixel hash dengan fixture
  `tests/corpus/golden.{html,css}`.
- `fuzz/fuzz_targets/image_decode.rs`: byte sembarang → decoder PNG/JPEG/WebP/GIF atau SVG
  dengan batas pixel.
- `fuzz/fuzz_targets/layout_paint.rs`: HTML+CSS malformed → style → layout →
  frame → encode/decode → rasterisasi 64x64 dengan batas resource. Target
  fuzz M2 (`style_engine`) juga telah diperbaiki agar mengompilasi terhadap
  API parser saat ini. `cargo-fuzz` belum terpasang di lingkungan lokal, jadi
  soak fuzz belum dijalankan; harness telah dicek dengan
  `cargo check --manifest-path fuzz/Cargo.toml --bins`.
