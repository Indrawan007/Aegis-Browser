# Dukungan CSS dan Style (M2)

Status: **Phase 2 (M2) — CSS parser, selector matching, cascade, dan computed
style**, crate `aegis-css` dan `aegis-style`. Mulai M3, `ComputedStyle`
dikonsumsi oleh `aegis-layout`, `aegis-compositor`, dan `aegis-renderer`;
lihat `docs/layout-paint-support.md` untuk cakupan layout/paint. Dokumen ini
mencatat subset CSS yang diimplementasikan, API publik, serta deviasi yang
diketahui. Belum ada JavaScript, networking, atau binary browser.

## 1. Pemisahan crate

- `aegis-css` tidak mengetahui DOM dan hanya bergantung pada `thiserror`.
  Crate ini berisi tokenizer, parser, AST selector, media query, dan tipe nilai
  dasar (warna, panjang, persentase).
- `aegis-style` bergantung pada `aegis-css` dan `aegis-dom`. Crate ini
  melakukan selector matching terhadap arena DOM, cascade, inheritance, CSS
  variables, dan menghasilkan `ComputedStyle` bertipe.
- Kedua crate memakai `#![forbid(unsafe_code)]`, edition 2024, dan tidak
  melakukan I/O, akses jaringan, atau telemetry.

## 2. API publik

### `aegis-css`

- Tokenizer: `tokenize(&str) -> Vec<Token>` dengan token `Ident`, `Function`,
  `AtKeyword`, `Hash { value, id }`, `String`, `BadString`, `Url`, `BadUrl`,
  `Delim(char)`, `Number`, `Percentage`, `Dimension`, `Whitespace`, `Colon`,
  `Semicolon`, `Comma`, bracket/paren/brace, `Cdo`, dan `Cdc`.
  Newline dinormalisasi (`\r\n`/`\r`/`\f` -> `\n`), NUL menjadi U+FFFD,
  komentar `/* ... */` dilewati, escape CSS dan string/URL di-decode.
- Parser: `Stylesheet::parse` / `parse_stylesheet`, `parse_declarations`,
  `parse_declaration_block`, `parse_component_values`,
  `parse_component_values_from_tokens`, `trim_whitespace`.
  AST: `ComponentValue`, `BlockKind`, `Declaration`, `StyleRule`, `MediaRule`,
  `Rule::{Style, Media}`, `Stylesheet`. Nama properti standar di-lowercase;
  nama custom property (`--*`) dipertahankan case-sensitive. `!important`
  dicatat per declaration. Input malformed dipulihkan secara lenient dan tidak
  pernah panic.
- Selector: `SelectorList::parse` / `parse_str`, `ComplexSelector`,
  `CompoundSelector`, `SimpleSelector`, `Combinator`, `AttributeSelector` +
  `AttributeOperator`, `PseudoClass`, `NthPattern`, dan `Specificity`.
- Media query: `MediaQueryList::parse` / `parse_str`, `MediaQuery`,
  `MediaType`, `MediaContext`, `ColorScheme`, `Orientation`,
  `LengthComparison`, `MediaFeature`.
- Nilai: `Color` (named color, hex 3/4/6/8 digit, `rgb()`/`rgba()`,
  `hsl()`/`hsla()`, `light-dark()` yang selalu memilih warna terang, alpha), `Length`/`LengthUnit`/`LengthContext` (`px`, `em`,
  `rem`, `ex`, `ch`, `vw`, `vh`, `vmin`, `vmax`, `pt`, `pc`, `in`, `cm`, `mm`,
  `q`), `LengthPercentage`, serta helper `parse_ident`, `parse_number`,
  `parse_integer`, `parse_percentage`, `is_color_ident`.

### `aegis-style`

- `StyleEngine`: `new()`, `with_media(MediaContext)`, `media()`,
  `set_media()`, `add_author_stylesheet` / `add_author_css`,
  `add_user_stylesheet` / `add_user_css`, `clear_author_stylesheets()`,
  `user_agent_stylesheet()`, `compute_style(Document, NodeId)` (termasuk
  ancestor yang diperlukan), dan `compute_styles(&Document)` untuk seluruh
  elemen.
- `StyledDocument`: `get`, `contains`, `len`, `is_empty`, `iter`.
- `ComputedStyle`: nilai typed untuk color/background, display, position,
  inset (`top`/`right`/`bottom`/`left`), width/height, margin, padding, border
  per sisi, font family/size/weight/style, line-height, text-align,
  overflow-x/y, flexbox
  (direction/wrap/grow/shrink/basis/justify/align/order), grid template
  columns/rows, grid-auto-flow, row/column gap, dan `custom_properties`.
- `StyleError`: `Dom(DomError)` atau `NotElement(NodeId)`. Node non-element
  ditolak tanpa panic.

- `ComputedStyle::css_value(property, UsedSizes)` memberi nilai akhir sebagai teks, untuk
  `getComputedStyle`. `COMPUTED_PROPERTIES` berisi nama properti yang dikenalnya.
- Aturan dicari lewat ID, class, atau nama elemen di bagian terakhir selector, jadi setiap elemen
  hanya dicocokkan dengan sebagian kecil aturan. Elemen tanpa custom property sendiri berbagi milik
  induknya.

## 3. Selector matching

Didukung:

- Type, universal (`*`), class (`.x`), ID (`#x`), dan attribute selector
  (`[a]`, `=`, `~=`, `|=`, `^=`, `$=`, `*=`, flag `i`).
- Combinator descendant, child (`>`), next-sibling (`+`), subsequent-sibling
  (`~`).
- Pseudo-class: `:root`, `:scope` (elemen tempat `querySelector`, `matches`, atau `closest`
  dimulai; di stylesheet sama dengan `:root`), `:empty`, `:first-child`, `:last-child`,
  `:only-child`, `:first-of-type`, `:last-of-type`, `:only-of-type`,
  `:nth-child`, `:nth-last-child`, `:nth-of-type`, `:nth-last-of-type`
  (`odd`/`even`/`An+B`), `:not`, `:is`, `:where`, `:link`, `:checked`,
  `:disabled`, `:enabled`, `:focus`, `:focus-visible`, `:focus-within`,
  `:placeholder-shown`, `:read-only`, `:read-write`, `:required`, `:optional`.
- `:is()` mengambil specificity tertinggi argumen, `:where()` bernilai nol,
  `:not()` menambahkan specificity argumen. `NthPattern::matches` dan
  perhitungan specificity memakai overflow-safe arithmetic.
- Pseudo-class dinamis (`:visited`, `:hover`, `:active`,
  `:target`) tidak pernah match.
- `appearance: none` menghapus gambar bawaan kotak centang, radio, dan panah `<select>`.
  Dari `outline` hanya dibaca apakah ada: `outline: none` menghapus garis fokus.
- Pseudo-element:
  - `::before` dan `::after` (juga dengan satu titik dua untuk nama lama seperti
    `:after`) menghasilkan box nyata bila `content`-nya ada dan `display` bukan
    `none`. Isi `content`: string, `attr(nama[, "fallback"])` dari atribut elemen
    pemiliknya, `url(...)` (box-nya ada, gambarnya tidak digambar sebagai isi),
    `counter(...)`/`counters(...)` (dihitung kosong, counter belum disimpan), dan
    `open-quote`/`close-quote`/`no-open-quote`/`no-close-quote` (tanda kutip biasa).
    Maksimum 64 bagian. Box ini ikut alur layout biasa: sebagai isi block/inline,
    item flex dan grid, float, atau posisi absolute/fixed. `display: flex`/`grid`
    pada pseudo-element ditata sebagai block. Gaya pseudo mewarisi dari elemen
    pemiliknya. `clear` pada `::after` tanpa `content` tetap membuat elemennya
    mencakup float di dalamnya ("clearfix").
  - Pseudo-element lain (`::marker`, `::selection`, dll.) diparse, tetapi tidak
    ditampilkan.
- `position: sticky` dengan inset (`top`/`right`/`bottom`/`left`): box tetap pada
  tempatnya di layout, lalu digeser saat painting mengikuti scroll, dibatasi isi
  parent-nya. Scrollport-nya adalah ancestor yang dapat digulir pada sisi itu,
  atau viewport. Tanpa inset, perilakunya seperti `relative` tanpa geseran.

## 4. Cascade, inheritance, dan CSS variables

Urutan prioritas cascade (rendah ke tinggi):

1. UA normal
2. User normal
3. Author normal
4. Inline normal
5. Author `!important`
6. Inline `!important`
7. User `!important`
8. UA `!important`

Di dalam rank yang sama, specificity dan urutan sumber (termasuk urutan
stylesheet serta declaration) menentukan pemenang. Shorthand diekspansi
menjadi longhand saat cascade; declaration dengan sintaks invalid atau properti
tidak dikenal diabaikan tanpa menggeser pemenang valid lainnya.

- **Inheritance:** properti inherited (`color`, font, text-align,
  line-height, dan lainnya) diwarisi dari parent; non-inherited kembali ke
  initial value. `initial`, `inherit`, dan `unset` didukung untuk longhand,
  shorthand, dan custom property. `revert` saat ini diperlakukan seperti
  `unset` (lihat batasan).
- **Custom properties:** dideklarasikan `--nama: nilai`, case-sensitive,
  diwarisi, dan disubstitusi via `var(--nama[, fallback])` termasuk `var()`
  bersarang. Missing reference memakai fallback atau membuat declaration
  invalid at computed-value time (non-inherited menjadi initial, inherited
  mewarisi parent). Cycle dan kedalaman > 32 ditolak/fallback; tidak ada
  panic. `var()` juga diselesaikan di dalam shorthand.
- **Font-relative dan viewport lengths:** `em` relatif terhadap font-size
  elemen (untuk `font-size` sendiri terhadap parent), `rem` terhadap root
  font size, `ex`/`ch` memakai aproksimasi 0.5em, `vw`/`vh`/`vmin`/`vmax`
  terhadap `MediaContext`. Persentase dipertahankan pada computed value untuk
  layout, kecuali yang dikonversi (mis. `line-height` dan `font-size`).
- **Warna:** `currentColor` pada border/background memakai computed `color`.
  Border color yang tidak dideklarasikan default ke `color` elemen. Border
  width dinormalisasi ke 0 bila border style `none`/`hidden`.

## 5. Properti dan shorthand yang didukung

- Color: `color`, `background-color`.
- Gambar latar: `background`, `background-image` (`url()` dan gradien), `-position` (juga `-x`/`-y`),
  `-size`, `-repeat`, `-origin`, dan `-clip`, dengan maksimum 64 lapis. Mask memakai
  properti yang sama dengan awalan `mask-` atau `-webkit-mask-`. Alamat relatif mengacu
  ke stylesheet-nya (`StyleEngine::add_author_css_from`).
- Gradien: `linear-gradient()`, `radial-gradient()`, `conic-gradient()`, bentuk `repeating-*`,
  dan `-webkit-linear-gradient()` lama, dengan maksimum 100 bagian. Berlaku untuk latar dan
  mask. Ruang warna seperti `in oklab` diterima, tetapi warna selalu dicampur dalam sRGB.
- Sudut dan bayangan: `border-radius` (+ longhand per sudut, bentuk `x / y`, dan
  `border-start-start-radius` dkk.) serta `box-shadow` (maksimum 32, juga `inset`), keduanya
  juga dengan awalan `-webkit-`.
- Tumpukan: `z-index`, `visibility` (`collapse` sama dengan `hidden`), `opacity`,
  `translate`, dan dari `transform` hanya fungsi geser (`translate*()` dan `matrix()`).
  Fungsi lain sah tetapi tidak berpengaruh, dan geseran sesudahnya diabaikan.
- Box: `display`, `position`, `top`, `right`, `bottom`, `left`, `inset`, `content`, `width`,
  `height`, `min-width`, `max-width`, `min-height`, `max-height`, `box-sizing`,
  `margin` (+ longhand), `padding` (+ longhand), `border`,
  `border-top/right/bottom/left`,
  `border-width`, `border-style`, `border-color` (+ longhand per sisi).
- Bentuk: `aspect-ratio` (`auto`, rasio, atau keduanya), `object-fit`, dan
  `object-position`.
- Font/text: `font-family`, `font-size`, `font-weight`, `font-style`,
  `line-height`, `font` shorthand, `white-space`, `text-align`, `direction`, `unicode-bidi`,
  `text-decoration`/
  `text-decoration-line` (`underline`, `line-through`, `none`; nilai lain yang sah
  diterima tanpa efek).
- Properti logis `margin`, `padding`, `border`, dan `inset` dengan `-inline`/`-block`
  (+ `-start`/`-end`), dipetakan ke sisi fisik menurut `direction` elemen.
  `inline-size`, `block-size`, dan `writing-mode` belum didukung.
- Tabel dan daftar: `vertical-align` (`baseline`/`top`/`middle`/`bottom`),
  `border-collapse`, `border-spacing`, `list-style-type`, dan `list-style`.
- Overflow: `overflow`, `overflow-x`, `overflow-y`. Pada `<html>` dan `<body>` nilainya
  berlaku untuk viewport, dan halaman selalu dapat digulir, juga dengan `hidden`:
  banyak situs mengunci halaman sampai skripnya siap.
- `pointer-events`: `none` membuat elemen tidak menangkap klik.
- Float: `float` dan `clear`, termasuk `inline-start` dan `inline-end`.
- Flexbox: `flex-direction`, `flex-wrap`, `flex-flow`, `flex`,
  `flex-grow`, `flex-shrink`, `flex-basis`, `justify-content`, `align-items`,
  `align-self`, `order`.
- Grid dasar: `grid-template-columns`, `grid-template-rows`,
  `grid-auto-flow`, `gap`/`grid-gap`, `row-gap`, `column-gap`, track size
  (`px`/persen/`calc()`/`fr`/`auto`/`min-content`/`max-content`).
- Fungsi `calc()`, `min()`, `max()`, dan `clamp()` pada semua panjang, persentase, dan
  angka, termasuk di dalam `var()`. Kedalaman dibatasi 32 dan jumlah operan 256.
- CSS-wide keywords: `initial`, `inherit`, `unset`.
- Properti lain (termasuk vendor prefix/unknown) diabaikan dengan aman.

UA stylesheet minimal mencakup default `display` HTML (block, inline, list-item,
table keluarga), `head`/`style`/`script`/`meta`/`link`/`title`/`base`/`template`
`display: none`, `body { margin: 8px }`, `strong/b` bold, `em/i/cite/dfn`
italic, heading ukuran/bold, `pre/code/kbd/samp` monospace,
`small`/`big`, link `a:any-link` biru bergaris bawah, `u/ins` bergaris bawah,
`s/strike/del` dicoret, serta margin bawaan untuk paragraf, heading, daftar,
`blockquote`, `figure`, `dd`, `pre`, dan `hr`.

Atribut tampilan HTML menjadi declaration author berspesifisitas nol sebelum
stylesheet mana pun, sehingga CSS halaman selalu mengalahkannya:

- `width`/`height` pada `img`, `svg`, tabel, sel, `col`, dan `tr` (hanya yang berlaku).
- `nowrap` pada `td` dan `th`.
- `bgcolor` dan `background` pada `body`, tabel, dan bagiannya; `align` dan `valign`.
- `align` (`left`/`right`) pada `img` dan `table` menjadi `float`; `clear` pada `br`.
- `cellpadding`, `cellspacing`, dan `border` pada `table`.
- `type` pada `ol`, `ul`, dan `li`.
- `dir` (`ltr`, `rtl`, `auto`) pada semua elemen. `<bdi>` tanpa `dir` sama dengan `auto`.

`align` pada bagian tabel dan `div`, serta `<center>`, juga menggeser block yang lebih
sempit dari induknya (`-webkit-left`/`-webkit-right`/`-webkit-center`).

## 6. Media query

- Query list dipisah koma (OR); `not`/`only` dan `and` didukung. Media type:
  `all`, `screen`, `print`, `speech`; type tak dikenal tidak match.
- Feature: `width`, `height` dengan `min-`/`max-` serta range syntax
  (`>=`, `<=`, `>`, `<`, `=`), juga dengan `calc()`, `orientation`, `prefers-color-scheme`;
  feature tak dikenal dievaluasi false.
- `MediaContext::default()` = 1024x768, `Screen`, `Light`.

## 7. Test, corpus, dan fuzz

- `crates/aegis-css/tests/css.rs`: tokenizer, escape/comment/url/string,
  parser rule/declaration/`!important`/media, malformed recovery, selector
  AST/specificity/nth/attributes, media query, warna/panjang, corpus
  determinisme, dan deterministic malformed fuzz smoke.
- `crates/aegis-css/tests/corpus/css/*.css`: sampel selector, media, properti,
  dan CSS malformed.
- `crates/aegis-style/tests/style.rs`: UA defaults, cascade origin/importance/
  specificity/source order, shorthand dan komponen nilai, background/font/
  overflow/flex/grid, inheritance dan CSS-wide keyword, resolusi panjang
  relatif/persentase, CSS variables/fallback/cycle, inline style, selector
  matching, `:where`/`:is`/`:not` specificity, media query, API error, serta
  deterministic malformed HTML+CSS fuzz smoke.
- `fuzz/`: target `css_parser` (parser determinisme) dan `style_engine`
  (HTML + CSS malformed, invariant DOM, computed style finite) di samping
  target HTML M1 dan target M3 `layout_paint`. Jalankan dengan
  `cargo fuzz run css_parser`, `cargo fuzz run style_engine`, atau
  `cargo fuzz run layout_paint` setelah `cargo-fuzz` terpasang.
- Catatan: `cargo-fuzz` dan `cargo-deny` belum terpasang di lingkungan lokal;
  harness disiapkan tetapi soak fuzz/deny belum dijalankan lokal.

## 8. Deviasi dan batasan yang diketahui

Ini bukan implementasi CSS lengkap dan belum diklaim lulus WPT.

- **`revert`**: saat ini sama dengan `unset` (tidak melakukan rollback ke origin
  sebelumnya), karena model cascade belum menyimpan deklarasi per-origin
  setelah resolusi.
- **`revert-layer`/`@layer`**, `@import`, `@supports`, `@font-face`, `@keyframes`
  tidak diimplementasikan; at-rule tak dikenal diabaikan.
- **Nilai:** `env()`, fungsi matematika lain (`round()`, `abs()`, dll.), warna modern
  (`oklch`, `lab`, `color-mix`) tidak menghasilkan computed value. `image-set()`,
  `-webkit-gradient()`, dan `-webkit-radial-gradient()` tidak digambar: bila tidak ada gambar
  lain atau warna di sampingnya, declaration dianggap invalid sehingga cadangan sebelumnya
  berlaku. Mask yang memuat salah satunya selalu diabaikan. Sudut di dalam gradien tidak
  menerima `calc()`. `text-shadow`, `filter`, dan `clip-path` belum berpengaruh. `currentColor` didukung terbatas pada properti warna.
- **Shorthand:** `background-attachment`, `mask-mode`, dan `mask-composite` tidak
  berpengaruh. `font` mensyaratkan ukuran dan family; variasi `font`
  lanjutan (stretch, variant, oblique angle) tidak didukung. `grid` shorthand
  dan `grid-template-areas` belum ada; `grid-template-columns/rows` hanya daftar
  track tanpa named line, `repeat()`, atau `minmax()`.
- **Selector:** belum ada `:has()`, `:nth-child(An+B of S)`, namespace selector
  (`ns|tag`), `:hover`, `:active`, atau `:target`. Pseudo-element tidak pernah
  match, kecuali untuk clearfix. Specificity `:is()`/`:not()` dihitung dari AST saat parse.
- **Media query:** hanya fitur yang tercantum; fitur `aspect-ratio`, `resolution`,
  `hover`, `prefers-reduced-motion`, dan range syntax pada fitur selain
  width/height belum didukung. Panjang di media feature di-resolve dengan
  konteks tetap 16px (bukan font/viewport aktual), sehingga unit relatif di
  media query tidak mengikuti konteks halaman.
- **Cascade:** tidak ada animasi/transition, `@layer`, scoping, atau shadow DOM.
  Inline style hanya dibaca dari attribute `style`. `StyleEngine` sendiri tidak
  mengekstrak elemen `<style>`; orkestrasi `Renderer` M3 mengumpulkan teks
  elemen `<style>` sebagai author CSS setelah stylesheet dari pemanggil.
- **Custom property:** nilai disimpan sebagai teks hasil serialisasi ulang,
  bukan token stream asli; cycle/kedalaman dibatasi 32 dan variabel yang gagal
  di-resolve dianggap invalid. Custom property inheritance mengikuti parent,
  tetapi `var()` di dalam nama property atau media/selector tidak didukung.
- **Computed style:** belum ada penanganan putaran dan skala pada `transform`,
  `cursor`, unit
  viewport dinamis (`dvh`/`svh`/`lvh`), atau `@media` container queries.
- **Layout:** M3 sudah memiliki box tree, line breaking, text measurement,
  flex/grid, scroll, dan paint.
  Lihat `docs/layout-paint-support.md` untuk detail dan aproksimasi.
