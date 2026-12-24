# Dukungan HTML dan DOM (M1)

Status: **Phase 1 (M1) — sebagian**, library `aegis-dom` dan `aegis-html`.
Dokumen ini mencatat subset WHATWG HTML parsing yang diimplementasikan,
batas resource, dan deviasi yang diketahui. Tidak ada binary browser,
networking, CSS, layout, atau JavaScript pada tahap ini.

## 1. API publik

### `aegis-dom`

- `Document` adalah arena generasional (`Vec` slot + free list) dengan
  `NodeId { index, generation }`. Handle lama menjadi stale setelah node
  dihancurkan dan operasi mengembalikan `DomError::NotFound`.
- `Document` bersifat thread-affine (`!Send`, `!Sync`) dan tidak memakai
  `Rc<RefCell<Node>>`.
- Node: `Document`, `Doctype`, `Element`, `Text`, `Comment`.
- Operasi: `create_element/text/comment/doctype`, `append_child`,
  `insert_before`, `remove_child`, `append_text` (menggabungkan text node
  bersebelahan), `destroy_subtree`, attribute CRUD dengan normalisasi nama
  ASCII lowercase, `text_content`/`set_text_content`, traversal
  (`descendants`, `ancestors`, `previous_sibling`, `next_sibling`,
  `document_element`, `get_element_by_id`).
- Invariant yang ditegakkan: tidak ada cycle/shared child/self-insertion,
  document hanya punya satu element dan satu doctype dengan doctype sebelum
  element, komentar boleh di document, text tidak boleh child langsung
  document, leaf node tidak punya child, doctype hanya di bawah document.
- Setiap mutasi menandai `DirtyFlags` (`STYLE`, `LAYOUT`, `PAINT`, `ALL`)
  untuk invalidasi inkremental; `take_dirty`, `mark_clean`, `dirty`.
- Lifecycle dokumen: `Loading -> Interactive -> Complete`; transisi mundur
  ditolak.
- Event target dasar: listener per node, opsi `capture`/`once`, fase
  capture → target → bubble, `stop_propagation`,
  `stop_immediate_propagation`, `prevent_default` hanya untuk event
  cancelable, listener `Rc<dyn Fn(&mut Event)>` hanya menerima `&mut Event`
  (tidak dapat memutasi/mere-entri dokumen).
- `check_invariants()` tersedia untuk test, corpus, dan fuzz.

### `aegis-html`

- `HtmlParser::new()` / `with_limits(ParserLimits)`.
- Input inkremental: `feed(&str)`, `feed_bytes(&[u8])`, `finish()` idempoten,
  `document()`, `into_document()`. `feed` setelah `finish` mengembalikan
  `HtmlError::AlreadyFinished`.
- Convenience: `parse_document(&str)`, `parse_document_bytes(&[u8])`.
- `Tokenizer` publik dengan token `Doctype`, `StartTag`, `EndTag`,
  `Comment`, `Characters` untuk unit test/fuzz.
- `ParserLimits { max_nodes, max_depth }` default `max_nodes = 500_000`
  (termasuk node document) dan `max_depth = 512` (`html` = kedalaman 1).
  Melebihi batas mengembalikan `HtmlError::NodeLimitExceeded` atau
  `HtmlError::DepthLimitExceeded`. Error DOM lain dibungkus
  `HtmlError::Dom`.
- Malformed markup tidak pernah menghasilkan error parser; parser melakukan
  recovery. Error hanya untuk batas resource, pelanggaran kontrak DOM
  internal, atau pemakaian API yang salah.

## 2. Tokenizer yang didukung

- Decoder UTF-8 inkremental pada `feed_bytes`: code point yang terpotong di
  batas chunk ditahan sampai chunk berikutnya/finish; sequence invalid
  menjadi U+FFFD.
- Normalisasi newline `\r\n` dan `\r` menjadi `\n` lintas chunk; NUL
  menjadi U+FFFD di data/rawtext/rcdata/comment/attribute/doctype.
- Nama tag dan attribute ASCII lowercase; attribute duplikat: nilai pertama
  dipertahankan; nilai quoted (`"`/`'`), unquoted, dan kosong; flag
  self-closing pada start tag.
- Komentar: `<!-- -->`, `<!-->`, `<!--->`, `--!>`, komentar tak tertutup
  saat EOF, bogus comment (`<?...>`, `<!...>`), deklarasi `[CDATA[...]]`
  dianggap bogus comment (HTML namespace).
- Doctype: nama opsional, PUBLIC/SYSTEM public/system identifier, kasus
  malformed dengan `force_quirks` (namun mode quirks tidak memengaruhi tree
  builder M1).
- Character reference:
  - Numeric desimal `&#...;` dan heksadesimal `&#x...;`; code point 0,
    surrogate, dan > `0x10FFFF` menjadi U+FFFD; mapping C1 `0x80..=0x9F`
    mengikuti aturan HTML.
  - Named: subset tabel legenda HTML4/common (core XML/HTML, spasi,
    tipografi, mata uang, matematika, huruf Yunani, Latin-1, Latin extended).
    Pola legacy tanpa `;` didukung untuk entity yang tercantum.
  - Aturan historis attribute: reference legacy tanpa `;` tidak didekode
    bila diikuti alfanumerik atau `=`.
  - Entity yang tidak dikenal dibiarkan literal; prefix terpanjang yang
    cocok dipakai.
- Rawtext/RCDATA: `title` dan `textarea` (RCDATA, entity didekode, tag
  literal), serta `script`, `style`, `xmp`, `iframe`, `noembed`,
  `noframes` (rawtext, tanpa entity). End tag yang cocok (`</nama ...>`)
  menutup elemen; end tag tidak cocok menjadi teks. `plaintext` menelan
  seluruh sisa input sebagai teks.

## 3. Tree builder yang didukung

Insertion mode: `Initial`, `BeforeHtml`, `BeforeHead`, `InHead`, `AfterHead`,
`InBody`, `Text`, `InTable`, `InTableBody`, `InRow`, `InCell`,
`InCaption`, `InColumnGroup`, `AfterBody`, `AfterAfterBody`.

- Skeleton implisit `html`/`head`/`body` selalu dibuat saat finish.
- Void element: `area`, `base`, `basefont`, `bgsound`, `br`, `col`,
  `embed`, `frame`, `hr`, `img`, `input`, `keygen`, `link`, `meta`,
  `param`, `source`, `track`, `wbr`.
- Komentar sebelum `html` masuk document; komentar dalam `head`/`body`
  mengikuti posisi parser.
- Auto-close optional end tag untuk `p`, `li`, `dd`, `dt`, `h1`–`h6`,
  `option`, `optgroup`, `rb`/`rt`/`rp`/`rtc`, serta elemen blok umum
  (misalnya `div`, `section`, `ul`, `ol`, `table`, `button`).
- Tabel: `caption`, `colgroup`/`col`, `tbody`/`thead`/`tfoot`, `tr`,
  `td`/`th`; `tbody` dan `tr` implisit; penutupan sel/baris/tabel
  mengembalikan insertion mode; nested table ditangani dengan menutup
  tabel saat ini lalu memproses ulang start tag.
- Newline pertama setelah `<pre>`, `<listing>`, `<textarea>` diabaikan.
- Saat `finish()`, lifecycle dokumen dimajukan `Loading -> Interactive ->
  Complete` dan sisa input yang tertahan di decoder/parser di-flush.

## 4. Corpus, test, dan fuzz

- `crates/aegis-html/tests/html.rs`: unit/integration test parser, limit,
  lifecycle, incremental, chunk-boundary equivalence (string/byte split),
  corpus malformed, dan deterministic malformed fuzz smoke.
- `crates/aegis-html/tests/tokenizer.rs` dan unit test internal: tokenizer,
  entity, numeric mapping, komentar, doctype, rawtext/rcdata, chunk split.
- `crates/aegis-dom/tests/dom.rs`: arena/traversal/mutasi/constraint/
  stale handle/attribute/text/lifecycle/dirty/event dispatch.
- `crates/aegis-html/tests/corpus/html/*.html`: sampel malformed
  (unclosed, stray end tags, komentar/doctype, tabel, attribute, rawtext,
  garbage/Unicode).
- `fuzz/` (di-exclude dari workspace): target `html_parser` dan
  `html_tokenizer` untuk cargo-fuzz. Target parser juga membandingkan hasil
  parse utuh vs parse chunk dan memeriksa `check_invariants()`.
  Jalankan dengan `cargo fuzz run html_parser` setelah cargo-fuzz terpasang.
- Catatan: `cargo-fuzz` dan `cargo-deny` belum tersedia di lingkungan lokal
  saat M1 diselesaikan; harness disiapkan tetapi soak fuzz/deny belum
  dijalankan lokal. `scripts/check_deps.py` sudah dijalankan dan di-wire ke
  CI.

## 5. Deviasi dan batasan yang diketahui

Ini bukan implementasi WHATWG HTML5 penuh; belum diklaim lulus html5lib.

- **Foreign content**: elemen di dalam `<svg>`/`<math>` dapat menutup dirinya sendiri
  (`<path/>`), dan elemen HTML seperti `<p>` atau `<div>` mengakhirinya. Isi
  `foreignObject`, `desc`, dan `title` memakai aturan HTML. Namespace tidak
  disimpan dan nama tetap lowercase; penggambar SVG memulihkan nama seperti
  `linearGradient`. MathML tidak ditata khusus.
- **Active formatting elements / adoption agency**: tidak ada rekonstruksi
  formatting (`b`, `i`, `a`, dll.); misnested formatting tidak diadopsi.
  `<a>`/`<button>`/`<nobr>` tidak memiliki pointer formatting khusus.
- **Foster parenting**: konten non-tabel di dalam `table` (di luar mode
  tabel yang dikenal) diproses dengan aturan in-body di dalam elemen tabel
  saat ini, bukan dipindahkan sebelum tabel. Whitespace/non-whitespace di
  tabel juga tidak di-foster.
- **Script data escaped/double escaped states**: `script` diperlakukan
  sebagai rawtext sederhana; `<!--` dan `</script>` di dalam script tidak
  mengikuti state escaped penuh. Di
  `parse_document_with_scripts`, isi `noscript` hanya teks; di `parse_document` isinya
  elemen biasa.
- **Template**: isi `template` diparse (termasuk potongan tabel) dan tetap
  menjadi anak elemennya di DOM; `aegis-webapi` yang memisahkannya menjadi
  fragment. `template` di antara `</head>` dan `<body>` masuk ke body.
- **Select/option/optgroup** disederhanakan; tidak ada mode "in select"
  khusus, `select` ditutup oleh end tag biasa dan nested select tidak
  ditangani seperti spesifikasi.
- **Frameset** tidak diimplementasikan sebagai mode Dokumen; `frame` void
  diabaikan di body.
- **Head content misplaced**: `base`/`link`/`meta`/`title`/`style`/
  `script` yang muncul setelah `</head>` sebelum `<body>` diabaikan, bukan
  diproses ulang.
- **Quirks mode / doctype**: doctype dicatat (nama/public/system), tetapi
  tidak mengubah mode parsing. Duplicate doctype diabaikan. Tidak ada API
  doctype mode/standards mode.
- **Entity table**: hanya subset, bukan seluruh ~2200 named references
  WHATWG; entity di luar tabel menjadi teks literal.
- **Encoding**: hanya UTF-8. Tidak ada BOM stripping khusus, encoding
  sniffing, meta charset, atau override encoding; byte invalid menjadi
  U+FFFD.
- **Fragment parsing**: crate ini hanya mem-parsing dokumen penuh. `aegis-webapi`
  membungkus teks `innerHTML` dengan konteks tabel atau `select` bila perlu, lalu
  menyalin hasilnya.
- **Error reporting/lokasi**: tidak ada parse error list atau source span;
  malformed recovery senyap.
- **Nama elemen/attribute aneh**: `aegis-dom` memvalidasi nama secara
  longgar (mengizinkan karakter seperti `"`), tetapi menolak whitespace,
  control, `/`, `>`, NUL, dan nama kosong. Parser men-sanitize karakter
  terlarang pada nama menjadi U+FFFD agar input malformed tidak gagal;
  attribute dengan nama kosong dilewati. Validasi nama ketat ditunda.
- **Event**: event target dasar dengan dispatch capture/target/bubble melalui
  rantai parent (`dispatch_event`), `once`, `prevent_default` untuk event
  cancelable, dan callback `Rc<dyn Fn(&mut Event)>` yang tidak dapat
  memutasi dokumen. Belum ada default action, trusted flag, passive/composed
  flag, atau API path/event DOM lengkap.
- **Unsafe**: seluruh crate engine memakai `#![forbid(unsafe_code)]`.
