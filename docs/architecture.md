# Arsitektur Aegis Browser Engine

| Field | Nilai |
|---|---|
| Versi dokumen | 1.0 |
| Status | Proposed |
| Tanggal | 2026-12-19 |
| Sumber kebutuhan | `PRD.md` v1.0 |
| Cakupan | Arsitektur target, batas MVP, evolusi bertahap |
| Kepemilikan | Tim Aegis |

> Dokumen ini adalah desain arsitektur, bukan klaim bahwa fitur sudah diimplementasikan. Fakta yang diverifikasi dari repositori dipisahkan dari asumsi dan usulan.

---

## 1. Problem

### 1.1 Outcome yang dituju

Aegis harus menjadi browser engine desktop independen berbasis Rust yang memproses konten web tidak tepercaya dengan aman, meminimalkan tracking lintas situs, memisahkan data antar-situs, dan transparan dalam komunikasi jaringan. Diferensiasi utamanya bukan jumlah tracker yang diblokir, melainkan kombinasi **isolasi proses, kepemilikan data yang jelas, kebijakan privasi terpusat, dan tidak adanya telemetry tersembunyi**.

### 1.2 Kebutuhan fungsional utama

| Area | Kebutuhan | Komponen pemilik |
|---|---|---|
| Parsing | HTML tokenizer/parser, malformed input, DOM generation | `aegis-html`, `aegis-dom` |
| DOM | Node, attribute, traversal, mutation, event target | `aegis-dom` |
| CSS | Tokenizer/parser, selector, cascade, specificity, inheritance, variables, media query | `aegis-css`, `aegis-style` |
| Layout | Box model, block/inline, flex/grid, text measurement, scrolling, invalidation | `aegis-layout` |
| JavaScript | ECMAScript, event loop, DOM bindings, Web API dasar, resource limits | `aegis-js`, `aegis-webapi` |
| Networking | HTTP/1.1, HTTP/2, TLS, DNS/DoH, redirect, resource loading, interception | `aegis-network` |
| Storage | Cookie, localStorage, cache foundation, partitioning, deletion, profile isolation | `aegis-storage` |
| Privacy | Tracker blocking, cookie policy, fingerprinting resistance, permissions | `aegis-privacy` + enforcement points |
| Security | Process isolation, sandbox, IPC validation, resource limits | `aegis-security` + process binaries |

### 1.3 Quality attribute scenarios

| Atribut | Skenario | Verifikasi |
|---|---|---|
| Security | Saat renderer dieksploitasi konten web, renderer tidak dapat membuka socket, membaca profile DB, atau mengakses storage site lain; hanya IPC dengan capability miliknya yang tersedia. | Sandbox integration tests, capability tests, code review |
| Privacy | Saat top-level site A memuat resource tracker T, request diblokir sebelum DNS/TCP dan event tercatat lokal. | Privacy corpus integration test |
| Privacy | Saat iframe origin B tertanam di A, localStorage B hanya terlihat dengan partition key `(A, B)` dan tidak terlihat dari top-level C. | Partitioning integration test |
| Performance | Pada perangkat referensi, startup < 3 detik dan simple HTML < 500 ms setelah resource tersedia; UI tidak menunggu network. | Benchmark harness |
| Reliability | Malformed HTML 10 MB tidak menyebabkan crash; renderer crash hanya memengaruhi tab terkait. | Fuzzing + crash injection |
| Maintainability | Perubahan parser HTML tidak memerlukan perubahan network/storage. | Dependency graph CI |
| Portability | Build dan test berjalan di Linux x86_64. | CI |
| Testability | Parser dan IPC decoder dapat diuji tanpa proses/OS. | Unit test + fuzz target |
| Operability | Pengguna dapat melihat koneksi dan keputusan privasi tanpa telemetry. | `about:net`, `about:privacy` |

### 1.4 Constraints

- Core engine ditulis Rust; tidak memakai Chromium, Gecko, atau WebKit sebagai basis rendering.
- Library eksternal hanya untuk fungsi pendukung non-diferensiasi: TLS, kriptografi, window management, GPU abstraction, JavaScript runtime.
- Target desktop: Linux x86_64/ARM64. Windows dan macOS di luar cakupan.
- Roadmap 24 bulan; tim diasumsikan kecil. Ini constraint arsitektur, bukan detail proyek.
- Tidak ada telemetry, analytics, remote configuration tersembunyi, atau koneksi eksternal tanpa dokumentasi.
- Stack yang disetujui PRD: Tokio, Hyper, Rustls, `url`, wgpu, winit, SQLite, Serde, tracing, thiserror, Boa, cargo-fuzz.

### 1.5 Non-goals dan batas MVP

Non-goals PRD: mobile, extension ecosystem, cloud sync, built-in VPN, password manager, AI assistant, account system, WebRTC, WebGPU penuh, Service Worker penuh.

Batas MVP yang direkomendasikan (lebih sempit dari seluruh FR):

- **Masuk MVP:** HTML parser, DOM, CSS dasar, block/inline layout, text dan image rendering, JavaScript dasar via Boa, HTTP/HTTPS navigation, cookie, storage partitioning, third-party tracker blocking, permission manager dasar, no telemetry.
- **Ditunda:** flexbox/grid penuh, OOPIF/site isolation penuh, enkripsi at-rest, disk cache, SVG interaktif, media playback, download manager, aksesibilitas penuh, IME lanjutan.
- **Penting:** MVP adalah browser eksperimental, bukan daily driver. Klaim keamanan penuh (SEC-001/002) baru boleh dibuat setelah milestone multiprocess dan sandbox lulus pengujian. Sebelum itu, renderer dapat berjalan in-process untuk mempercepat pengembangan engine.

---

## 2. Current State

Fakta yang terverifikasi (update Phase 4/M4 + Phase 5/M5 storage foundation):

- Workspace Rust edition 2024 berisi crate library `aegis-core`, `aegis-ipc`,
  `aegis-security`, `aegis-dom`, `aegis-html`, `aegis-css`, `aegis-style`,
  `aegis-layout`, `aegis-compositor`, `aegis-renderer`, `aegis-js`,
  `aegis-webapi`, `aegis-network`, `aegis-storage`, dan `aegis-page`; belum ada
  GPU/wgpu backend untuk halaman. `apps/aegis-desktop` (jendela egui dengan satu
  halaman) dan `apps/aegis-snapshot` (PNG) memakai `aegis-page`, yang merender setiap
  halaman di proses terpisah dalam sandbox Linux.
- `aegis-dom` mengimplementasikan arena DOM generasional, constraint
  hierarki, dirty flags, lifecycle, dan event target dasar.
- `aegis-html` mengimplementasikan tokenizer dan tree builder HTML
  inkremental dengan batas resource, test corpus malformed, uji ekivalensi
  chunk, dan harness fuzz `fuzz/`.
- `aegis-css` (tanpa dependency DOM) mengimplementasikan tokenizer, parser
  stylesheet/declaration/selector/media, tipe warna/panjang/persentase, serta
  corpus CSS malformed.
- `aegis-style` mengimplementasikan selector matching pada DOM, cascade
  origin/importance/specificity/source order, inheritance, CSS variables,
  media query evaluation, shorthand expansion, dan `ComputedStyle` bertipe
  untuk properti M2; test golden/integration dan fuzz smoke tersedia.
- `aegis-layout` membangun `LayoutTree` terpisah dari DOM dengan box model,
  block/inline formatting, flexbox, grid dasar, text shaper deterministik,
  positioning, overflow/scroll metrics, resource limit, dan scroll offset
  terpisah dari geometri. `aegis-compositor` menyediakan display list, layer/
  frame, codec `AEGISFR1`, dan software rasterizer RGBA8. `aegis-renderer`
  mengorkestrasi pipeline parse → style → layout → paint/frame → rasterisasi
  dengan dirty flag, ekstraksi `<style>`, scroll tanpa relayout, dan golden
  layout/pixel test. GPU/wgpu belum diimplementasikan; software rasterizer
  menjadi jalur paint yang terverifikasi.
- `aegis-js` membungkus Boa untuk eksekusi JS terbatas dengan host binding
  eksplisit dan limit runtime. `aegis-webapi` menyediakan binding DOM/event/
  timer/console dan loader script klasik; `aegis-network` menyediakan client
  HTTP/1.1+HTTP/2+HTTPS ber-policy (TLS, redirect handling, cache terpartisi,
  interceptor, opsi DoH minimal) sebagai library.
- `aegis-storage` menyediakan SQLite storage per-profile terpartisi
  (localStorage, cookie jar, permission, privacy event) dengan quarantine saat
  DB korup. `aegis-privacy` menyediakan PDP minimal (tracker/mixed-content/
  referrer/credential/partition). `aegis-browser` menambah glue library awal
  (`BrowserNetwork` + adapter cookie storage) tetapi belum ada proses/browser
  broker end-to-end.
- `scripts/check_deps.py` memeriksa allowlist dependency antar-crate Aegis
  dan acyclicity; CI menjalankan fmt, clippy `-D warnings`, test, cek
  dependency, dan `cargo-deny`.
- Cakupan didokumentasikan di `docs/html-support.md`, `docs/css-support.md`,
  `docs/layout-paint-support.md`, `docs/js-webapi-support.md`,
  `docs/network-support.md`, `docs/storage-support.md`, dan
  `docs/privacy-support.md` (bukan klaim konformansi penuh).
- Semua target performa, keamanan, dan privasi di PRD belum tervalidasi oleh
  implementasi atau benchmark.

Implikasi arsitektur:

- Tidak ada kebutuhan migrasi atau backward compatibility pada fase awal.
- Arsitektur dapat menetapkan batas modul dan kontrak IPC sejak awal tanpa warisan desain.
- Risiko utama bukan integrasi, melainkan **over-scoping**. Urutan implementasi harus mengutamakan pipeline yang dapat diuji lebih dulu, bukan multiprocess penuh.
- Karena implementasi masih bertahap, dokumen ini memisahkan **target architecture** dari **staged implementation**. Target boleh ideal; implementasi harus evolusioner.

---

## 3. Proposed Design

### 3.1 Prinsip arsitektur

1. **Browser process adalah satu-satunya policy decision point tepercaya.** Renderer tidak pernah mengambil keputusan izin, privasi, atau jaringan.
2. **Capability over ambient authority.** Renderer tidak memiliki akses implisit ke filesystem, network, device, atau storage. Setiap akses memakai capability/IPC yang diberikan browser.
3. **Kepemilikan data eksplisit.** Renderer hanya memiliki state dokumen di memori. Data persisten dimiliki browser process. Cache jaringan dimiliki network process dengan partition key.
4. **Fail closed.** Jika sandbox, validasi, atau policy tidak tersedia, konten web tidak dimuat. Mode `--no-sandbox` hanya untuk debug build.
5. **Proses diperkenalkan saat memberi nilai nyata.** Jangan membuat proses baru hanya karena diagram. Privacy Core dan Security Layer adalah modul, bukan proses terpisah.
6. **Engine crate adalah library murni.** Hanya process binary yang melakukan spawn, IPC, dan I/O platform.
7. **Privasi terpusat, enforcement terdistribusi.** Kebijakan dievaluasi di browser; network, renderer, GPU, dan storage hanya menegakkan keputusan.
8. **Tidak ada koneksi atau konfigurasi tersembunyi.** Semua endpoint eksternal didokumentasikan; update check dan DoH bersifat eksplisit.
9. **Evolusi bertahap.** In-process renderer lebih dulu untuk memvalidasi engine; process split dan sandbox pada milestone keamanan.

### 3.2 System context

```mermaid
flowchart LR
    User([Pengguna]) --> Aegis[Aegis Desktop]
    Aegis -->|"HTTP/HTTPS"| Web[("Web")]
    Aegis -->|"DNS / DoH (opsional)"| Dns[("DNS Resolver")]
    Aegis -->|"profile lokal"| Disk[("Profile Storage")]
    Aegis -.->|"tidak ada telemetry"| None[["Tidak ada server Aegis"]]
```

Aegis tidak memiliki backend wajib. Satu-satunya koneksi eksternal adalah navigasi/resource yang diminta pengguna, resolver DNS yang dipilih, dan update check yang eksplisit (jika diaktifkan). Tidak ada safe-browsing lookup, analytics, atau remote config pada MVP.

### 3.3 Process architecture (target)

```mermaid
flowchart TB
    User([Pengguna]) --> UI

    subgraph Browser["Browser Process — trusted"]
        UI["Browser UI\n(tab, address bar, prompt, settings)"]
        Core["Browser Core\nnavigation, session, process manager"]
        Privacy["Privacy Core\npolicy decision point"]
        Storage["Storage Service\nSQLite, cookie jar"]
        Security["Security Layer\ncapability, sandbox policy"]
        Broker["IPC Broker / Resource Coordinator"]
        UI --> Core
        Core --> Privacy
        Core --> Storage
        Core --> Security
        Core --> Broker
    end

    subgraph Renderer["Renderer Process — untrusted, sandboxed"]
        Pipeline["HTML → DOM → Style → Layout → Paint"]
        JS["Boa + WebAPI"]
        Pipeline <--> JS
    end

    subgraph Network["Network Process — sandboxed"]
        Net["HTTP/1.1, HTTP/2, TLS, DNS, cache"]
    end

    subgraph GPU["GPU Process — sandboxed"]
        Gpu["Rasterizer + web-content compositor"]
    end

    Broker <-->|"capability IPC"| Pipeline
    Broker <-->|"authorized request only"| Net
    Broker <-->|"validated frame"| Gpu
    Net <-->|"TLS/HTTP"| Web[("Web")]
    Storage --> DB[("Profile DB")]
    Gpu -->|"shared-memory textures"| Broker
    UI -->|"final composite"| Window["OS Window / Surface"]
```

**Catatan penting:** Privacy Core dan Security Layer adalah modul lintas-proses, bukan proses sendiri. Membuat proses privasi terpisah akan menambah IPC, latency, dan attack surface tanpa kebutuhan scaling yang nyata pada desktop.

### 3.4 Tanggung jawab dan kepemilikan data per proses

| Proses | Trust level | Tanggung jawab | Data yang dimiliki | Sandbox |
|---|---|---|---|---|
| Browser | Trusted | UI chrome, navigation, session/history, process manager, permission manager, privacy policy, storage service, cookie jar, resource authorization, IPC broker | Profile DB, history, permissions, privacy event log, session state | Tidak disandbox; berjalan dengan privilege user normal, tanpa privilege OS tambahan |
| Renderer | Untrusted | HTML parsing, DOM, CSS/style, layout, JavaScript, paint, display list | Dokumen in-memory saja | Tidak ada network, tidak ada profile FS, hanya resource read-only yang di-bundle, tanpa device |
| Network | Network-facing, sandboxed | HTTP/1.1, HTTP/2, TLS, DNS/DoH, connection pool, HTTP cache | Transient connection/cache state | Hanya syscall jaringan, CA bundle, dan resolver config read-only; tanpa profile FS |
| GPU | Sandboxed | Rasterization, atlas, web-content layer compositing | GPU resource/atlas sementara | Hanya akses device GPU; tanpa network/FS |
| Utility (future) | Sandboxed | Decoder media/PDF yang berisiko | Tidak ada state persisten | Ditambahkan hanya jika decoder perlu isolasi tambahan |

### 3.5 Site isolation dan lifecycle proses

- **Site** didefinisikan sebagai `scheme + registrable domain (eTLD+1)` menggunakan Public Suffix List. IP address diperlakukan sebagai site berbasis IP; origin opaque (`data:`, `blob:`, `file:`) tidak mendapat storage persisten.
- **SiteInstance** mengikat satu renderer ke satu site dan satu browsing context group. Renderer tidak boleh berpindah site; navigasi cross-site melakukan process swap dan membuat `Document` baru.
- **Target:** satu renderer per site instance untuk top-level frame, dan OOPIF untuk cross-site iframe.
- **MVP/early phase:** renderer dapat berjalan in-process atau satu renderer per tab. Pada fase ini, cross-site iframe berada di renderer yang sama; ini **bukan** site isolation penuh dan tidak boleh diklaim sebagai SEC-001/002 yang selesai.
- **Cross-site navigation:** browser memilih/membuat renderer baru, mengirim `CommitNavigation`, menunggu unload lama, lalu mematikan renderer lama bila tidak lagi dipakai.
- **Crash/hang:** browser mendeteksi IPC disconnect atau watchdog timeout. Tab menampilkan halaman crash yang dirender browser (bukan renderer), lalu reload membuat renderer baru. Tab lain tidak terpengaruh. Crash loop dibatasi (mis. 3 kali dalam 60 detik) sebelum reload otomatis dinonaktifkan.
- **Batas proses:** jumlah renderer dibatasi dan dikonfigurasi. Tab background dapat di-evict dengan session restore; detail kebijakan ditunda sampai ada data benchmark memori.

### 3.6 Workspace dan crate architecture

```text
aegis/
├── Cargo.toml                 # workspace, resolver = "2"
├── rust-toolchain.toml
├── apps/aegis-desktop/        # binary: UI + browser runtime
├── crates/                    # library murni
├── processes/                 # binary/entry point per proses
├── tests/                     # integration, corpus, security, privacy
└── docs/                      # architecture, threat model, privacy model
```

| Crate | Tanggung jawab | Boleh bergantung pada | Tidak boleh bergantung pada |
|---|---|---|---|
| `aegis-core` | ID, `Site`, `Origin`, `StoragePartitionKey`, policy DTO, geometry, error dasar | `url`, `serde`, `thiserror` | Crate Aegis lain |
| `aegis-ipc` | Message enum, framing, versioning, shared-memory handle | `aegis-core`, `serde`, codec | Implementasi engine |
| `aegis-security` | Sandbox platform, capability, resource limit, validasi IPC | `aegis-core` | DOM, network, UI |
| `aegis-dom` | Arena DOM, node, attribute, traversal, event target | `aegis-core` | HTML, CSS, JS, network |
| `aegis-html` | Tokenizer, tree builder, parser | `aegis-core`, `aegis-dom` | CSS, style, layout |
| `aegis-css` | Tokenizer, parser, stylesheet/selector AST | `aegis-core` | DOM, style, layout |
| `aegis-style` | Selector matching, cascade, inheritance, computed style | `aegis-core`, `aegis-css`, `aegis-dom` | Layout, renderer, network |
| `aegis-layout` | Box tree, block/inline/flex/grid, text measurement, scroll | `aegis-core`, `aegis-dom`, `aegis-style` | Renderer, network, storage |
| `aegis-js` | Boa wrapper, realm, event loop hook, resource limit | `aegis-core`, Boa | DOM, WebAPI, network |
| `aegis-webapi` | DOM/Web API bindings, event, timer, fetch client, permission client | `aegis-core`, `aegis-css`, `aegis-dom`, `aegis-html`, `aegis-js`, `aegis-ipc`, `aegis-style` | Storage/network implementation |
| `aegis-compositor` | Display list, layer/tile, frame encoding, damage | `aegis-core` | DOM, layout, network |
| `aegis-renderer` | Orkestrasi pipeline dokumen dan frame | Semua crate engine renderer + `aegis-ipc` | Storage, network, privacy implementation |
| `aegis-network` | HTTP/TLS/DNS/cache, request execution | `aegis-core`, `aegis-ipc`, Hyper, Rustls | DOM, renderer, storage, privacy |
| `aegis-storage` | SQLite, cookie jar, localStorage, partition, deletion | `aegis-core` | Renderer, network, UI |
| `aegis-privacy` | Policy engine, tracker list, fingerprint profile, permission policy | `aegis-core` | Network/storage/renderer implementation |

**Aturan dependency yang ditegakkan di CI:**

1. `aegis-core` tidak boleh bergantung pada crate Aegis lain.
2. Tidak ada dependency cycle; dicek dengan `cargo metadata`.
3. Binary renderer tidak boleh me-link `aegis-storage`, `aegis-network`, atau `aegis-privacy`; hanya tipe policy di `aegis-core` dan client stub di `aegis-ipc`.
4. `aegis-css` tidak boleh mengetahui DOM; selector matching ada di `aegis-style`. Ini menjaga parser CSS tetap murni dan mudah di-fuzz.
5. `aegis-js` tidak boleh mengetahui DOM; binding ada di `aegis-webapi`. Ini menjaga runtime tetap dapat diuji tanpa dokumen.
6. `aegis-network` tidak boleh mengetahui cookie atau profile; cookie dilampirkan browser sebelum request diotorisasi.
7. `unsafe` dilarang secara default (`#![forbid(unsafe_code)]`). Pengecualian hanya di `aegis-security` (syscall sandbox), `aegis-compositor`/IPC (shared memory), dan FFI platform, dengan dokumentasi safety invariant dan review khusus.

Pemisahan `aegis-css`/`aegis-style` dan `aegis-js`/`aegis-webapi` sengaja dilakukan agar parser/runtime tidak bergantung pada model dokumen. Ini meningkatkan testability dan mengurangi coupling, dengan biaya satu lapisan trait/adaptor.

### 3.7 Renderer pipeline

```mermaid
flowchart LR
    Bytes[HTML bytes] --> Tokenizer --> TreeBuilder[Tree builder] --> DOM
    DOM --> Style[Style engine]
    CSS[Stylesheet] --> Style
    Style --> Layout
    Layout --> Paint[Paint / display list]
    Paint --> Compositor[Compositor frame]
    JS[Boa + WebAPI] <--> DOM
    JS <--> Style
    JS <--> Layout
    Compositor --> IPC[IPC ke browser]
```

**HTML dan DOM**

- Parser bersifat incremental: tokenizer menerima chunk byte, tree builder membangun DOM sambil menangani malformed HTML.
- DOM memakai arena: `Vec<Node>` dengan `NodeId { index, generation }`. Tidak ada graph `Rc<RefCell<Node>>`; ini menghindari cycle, mempercepat traversal, dan membuat ownership jelas. Generational index mencegah dangling handle setelah node dihapus.
- DOM bersifat thread-affine dan tidak `Send`. Semua akses berasal dari renderer main thread; pekerjaan I/O memakai Tokio di thread terpisah dan berkomunikasi lewat channel.
- Event target menyediakan listener registry, fase capture/bubble, dan `preventDefault`/`stopPropagation` dasar. Event dispatch berjalan di event loop renderer.
- Document lifecycle: `Loading`, `Interactive`, `Complete`; mutation memicu style/layout/paint invalidation dengan dirty bit, bukan rebuild total.

**CSS dan style**

- `aegis-css` hanya menghasilkan AST: rules, selectors, declarations, media queries, values. Tidak ada ketergantungan DOM.
- `aegis-style` melakukan selector matching terhadap DOM, cascade origin (user-agent, user, author), specificity, inheritance, CSS variables, dan computed style.
- Computed style diintern untuk mengurangi alokasi. Style invalidation memakai dirty subtree; restyle hanya node terdampak.
- Fitur awal: color, background, display, width/height, margin, padding, border, font, position, overflow, flexbox, basic grid. Untuk MVP, flexbox/grid dapat ditunda; arsitektur layout menyediakan trait algoritma agar penambahan tidak mengubah pipeline.
- Properti tidak dikenal diabaikan dengan aman, tanpa panic.

**Layout**

- Box tree dibangun dari DOM + computed style. Layout tree terpisah dari DOM agar perubahan layout tidak memutasi dokumen.
- Formatting context: block dan inline untuk MVP; flexbox dan grid sebagai algoritma terpisah di belakang trait `LayoutAlgorithm`.
- Text measurement memakai trait `TextShaper`. Implementasi saat ini (`aegis-text`) memakai font bundle, `skrifa` untuk membaca font, dan `ab_glyph_rasterizer` untuk rasterisasi glyph. `fontdb` tidak diperlukan karena font sistem tidak dibaca. Aksara Arab dibentuk dengan `harfrust`; `rustybuzz` ditolak karena bergantung pada `ttf-parser` yang tidak lagi dirawat. Urutan teks dua arah memakai `unicode-bidi`. Line breaking dan box layout tetap custom.
- Overflow dan scrolling dimodelkan di layout tree; scroll offset disimpan terpisah dari posisi layout agar scrolling tidak memicu relayout.
- Layout invalidation dipicu oleh perubahan style, ukuran viewport, font, atau konten. Frame scheduling menggabungkan invalidation dalam satu batch per frame.

**Paint dan compositor**

- Paint menghasilkan display list: rect, border, text run, image, clip, transform. Display list adalah format stabil dan tidak mengandung pointer.
- `aegis-compositor` mengubah display list/layer menjadi `CompositorFrame` yang dikirim ke GPU process melalui shared memory.
- Layerization awal sederhana: root layer + layer untuk elemen dengan scroll/transform. Layerization agresif ditunda sampai ada data performa.
- GPU process merasterisasi tile dan mengembalikan texture ke browser untuk komposisi akhir bersama UI tepercaya.

**JavaScript**

- Boa berjalan di renderer main thread. Renderer memakai `tokio::task::LocalSet` untuk task non-`Send`; I/O IPC berjalan di runtime Tokio, hasilnya dikirim sebagai event ke event loop.
- `aegis-js` menyediakan evaluasi script, realm/context, microtask queue, timer hook, dan batas eksekusi. `aegis-webapi` menyediakan host object dan binding DOM. Ukuran dan letak elemen diminta skrip lewat trait `PageLayout`; `aegis-page` mengisinya dari layout tree, sehingga `aegis-webapi` tidak bergantung pada layout.
- Resource limit bersifat best-effort: loop iteration limit, recursion/stack limit, heap limit, dan watchdog. **Boa bukan security boundary.** Batas keamanan sebenarnya adalah sandbox renderer; jika JS menyebabkan hang, renderer dapat dimatikan dan direstart.
- Error JavaScript tidak boleh mematikan browser; error dilaporkan ke console lokal dan event loop tetap berjalan.
- API surface memakai allowlist. Tidak ada filesystem, device, atau network langsung. `fetch`/XHR memakai IPC ke browser; `document.cookie`, localStorage, dan permission memakai IPC dengan validasi origin di browser.

**Gambar dan font**

- Decode gambar raster (PNG/JPEG/WebP/GIF) dilakukan di renderer yang sudah disandbox, bukan di GPU process, untuk mengurangi attack surface GPU. Ukuran, dimensi, dan jumlah gambar dibatasi.
- SVG statis digambar di renderer dengan `resvg`, tanpa skrip, teks, dan pemuatan dari luar. Media playback dan PDF tidak masuk MVP.
- Font yang tersedia dibatasi ke font bundle. Ini sekaligus mengurangi fingerprinting melalui enumerasi font sistem. Jika kompatibilitas membutuhkan font sistem, keputusan tersebut harus melalui review privasi.

### 3.8 Networking dan resource loading

**Model otorisasi**

Renderer tidak memiliki socket. Alur request:

1. Renderer mengirim `RequestResource` ke browser, berisi frame ID, URL, metode, tipe resource, dan konteks fetch.
2. Browser memetakan frame ID ke origin/site yang sudah di-commit; renderer tidak boleh mengklaim origin sendiri.
3. Privacy Core mengevaluasi `RequestContext` dan menghasilkan `PolicyDecision`.
4. Browser Storage Service melampirkan cookie yang sesuai partition (jika diizinkan) dan menerapkan referrer/header policy.
5. Browser mengirim `AuthorizedRequest` ke network process. Network process menolak request tanpa authorization yang valid.
6. Network process melakukan DNS, TLS, HTTP, dan mengembalikan response headers/body secara streaming.
7. Browser memvalidasi redirect, CORS, mixed content, dan MIME sebelum meneruskan body ke renderer.

**Network process**

- Hyper untuk HTTP/1.1 dan HTTP/2; Rustls untuk TLS; resolver sistem secara default, DoH opsional dengan provider pilihan pengguna.
- Connection pool dan HTTP cache dimiliki network process. Pada mode strict, pool dan cache dipartisi berdasarkan top-level site; cross-origin connection coalescing dan TLS session resumption lintas site dinonaktifkan untuk mengurangi linkability.
- Network process tidak menyimpan cookie dan tidak membaca profile. Ia hanya menerima request yang sudah diotorisasi dan partition key.
- Redirect tidak di-follow otomatis lintas origin. Network process mengembalikan response redirect ke browser; browser mengevaluasi ulang policy untuk hop berikutnya. Ini menambah round-trip, tetapi memastikan setiap hop melewati policy. Optimisasi redirect chain yang sudah diotorisasi ditunda sampai ada data latency.
- Timeout: connect, TLS handshake, response headers, dan idle body. Retry hanya untuk request idempoten (GET/HEAD) dengan batas dan jitter; POST tidak di-retry otomatis.
- Backpressure dan cancellation: renderer dapat membatalkan request; browser meneruskan cancellation ke network process. Body streaming memakai chunk berukuran terbatas.

**TLS dan transport**

- Sertifikat divalidasi dengan Rustls. Mode standard memakai platform trust store; mode strict dapat memakai bundled roots. Certificate error adalah hard failure; tidak ada silent downgrade atau bypass diam-diam. Jika HSTS diimplementasikan, HSTS tidak boleh dapat di-bypass.
- HTTP ke HTTPS di-upgrade jika memungkinkan. Active mixed content diblokir; passive mixed content diblokir pada mode strict.
- DNS prefetch, preconnect, dan speculative connection dinonaktifkan pada MVP. Jika ditambahkan, semuanya harus melalui policy yang sama dan terlihat di `about:net`.
- Revocation checking belum diselesaikan. Ini risiko residual yang harus dicatat di threat model; opsi jangka panjang termasuk OCSP stapling, CRLite, atau short-lived certificates.

**Cache**

- MVP: memory HTTP cache dengan key `(partition, URL, Vary)`. Disk cache ditunda agar deletion/encryption/partitioning tidak menjadi beban awal.
- Cache tidak boleh mengembalikan response dari partition lain. Cache deletion per site disediakan melalui IPC browser → network.
- Cache bukan sumber kebenaran data pengguna; kehilangan cache hanya memengaruhi performa.

### 3.9 Storage dan partitioning

**Kepemilikan**

- `aegis-storage` berjalan di browser process sebagai `StorageService`, dengan dedicated thread, koneksi SQLite WAL, dan API internal async berbasis channel. UI tidak pernah menunggu disk secara langsung.
- Renderer tidak pernah membuka file DB. Semua akses melalui IPC dan divalidasi terhadap frame/site/partition.
- Network process tidak memiliki cookie. Cookie jar dimiliki browser dan dilampirkan sebelum request diotorisasi.
- Setiap profile memiliki DB dan encryption key sendiri; profile berbeda tidak berbagi koneksi, partition, atau cache. Profile isolation diuji sebagai bagian dari FR-STORAGE-006.

**Partition key**

```rust
pub struct StoragePartitionKey {
    pub top_level_site: Site,
    pub origin: Origin,
}
```

- First-party: `top_level_site == site(origin)`.
- Third-party: `top_level_site` adalah site dokumen top-level, `origin` adalah origin frame.
- Origin opaque tidak mendapat storage persisten; data hanya in-memory/ephemeral.
- Semua API storage (cookie, localStorage, cache foundation, IndexedDB nanti) memakai key ini. Tidak ada akses lintas partition tanpa otorisasi eksplisit.

**Skema awal (indikatif)**

```sql
CREATE TABLE meta (key TEXT PRIMARY KEY, value BLOB NOT NULL);

CREATE TABLE partitions (
  partition_id INTEGER PRIMARY KEY,
  top_level_site TEXT NOT NULL,
  origin TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  key_id INTEGER, -- nullable sampai enkripsi at-rest diimplementasikan
  UNIQUE(top_level_site, origin)
);

CREATE TABLE cookies (
  partition_id INTEGER NOT NULL REFERENCES partitions(partition_id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  value BLOB NOT NULL,
  domain TEXT NOT NULL,
  path TEXT NOT NULL,
  expires_at INTEGER,
  secure INTEGER NOT NULL,
  http_only INTEGER NOT NULL,
  same_site INTEGER NOT NULL,
  PRIMARY KEY(partition_id, domain, path, name)
);

CREATE TABLE local_storage (
  partition_id INTEGER NOT NULL REFERENCES partitions(partition_id) ON DELETE CASCADE,
  key TEXT NOT NULL,
  value BLOB NOT NULL,
  PRIMARY KEY(partition_id, key)
);

CREATE TABLE permissions (
  top_level_site TEXT NOT NULL,
  origin TEXT NOT NULL,
  permission TEXT NOT NULL,
  state INTEGER NOT NULL,
  expires_at INTEGER,
  PRIMARY KEY(top_level_site, origin, permission)
);

CREATE TABLE history (
  id INTEGER PRIMARY KEY,
  url TEXT NOT NULL,
  title TEXT,
  visited_at INTEGER NOT NULL,
  top_level_site TEXT NOT NULL
);

CREATE TABLE privacy_events (
  id INTEGER PRIMARY KEY,
  occurred_at INTEGER NOT NULL,
  kind TEXT NOT NULL,
  top_level_site TEXT,
  origin TEXT,
  detail TEXT
);
```

**Kebijakan cookie**

- Default: cookie first-party diizinkan; third-party cookie diblokir. Partitioned third-party cookie dapat dipertimbangkan nanti, tetapi bukan default MVP.
- SameSite, Secure, HttpOnly, domain/path, dan expiry ditegakkan di browser.
- `document.cookie` dimediasi browser; renderer hanya menerima cookie untuk partition miliknya dan tidak dapat membaca HttpOnly.
- User dapat menambahkan exception per site; exception terlihat dan dapat dicabut.

**Enkripsi dan penghapusan**

- MVP: file profile dilindungi permission OS (0600) dan mengandalkan full-disk encryption pengguna. Ini **belum** memenuhi target enkripsi at-rest.
- Target: setiap partition memiliki data encryption key (DEK) yang dibungkus profile key; menghapus DEK = crypto-erasure. Alternatifnya SQLCipher. Keputusan ditunda (lihat §10), tetapi skema harus siap menyimpan key ID per partition.
- Secure deletion di SSD tidak dapat dijamin dengan overwrite. Karena itu crypto-erasure adalah strategi utama jangka panjang.
- Corruption handling: `PRAGMA quick_check` saat startup; DB korup dikarantina, dibuat ulang, dan pengguna diberi notifikasi. Migrasi schema memakai `user_version`, forward-only, dengan backup sebelum migrasi.

**Retensi**

- History, session, privacy event, dan cache memiliki batas retensi yang dapat dikonfigurasi.
- Opsi clear-on-exit dan delete-per-site tersedia.
- Privacy event log menyimpan metadata, bukan body; query string di-redact secara default.

### 3.10 Privacy Core

**Model PDP/PEP**

- **Policy Decision Point:** `aegis-privacy` di browser process.
- **Policy Enforcement Points:** browser Resource Coordinator (network authorization), network process (menolak request tanpa authorization), storage service (validasi partition), renderer WebAPI (fingerprint surface), GPU (batas readback canvas/WebGL).

**Request policy**

```rust
pub struct RequestContext {
    pub request_id: RequestId,
    pub top_level_site: Site,
    pub initiator: Origin,
    pub target: Url,
    pub resource_type: ResourceType,
    pub is_third_party: bool,
    pub method: Method,
    pub is_user_initiated: bool,
}

pub enum PolicyDecision {
    Allow(RequestAuthorization),
    Block(BlockReason),
    Modify(ModifiedRequest),
}

pub struct RequestAuthorization {
    pub request_id: RequestId,
    pub partition: StoragePartitionKey,
    pub header_policy: HeaderPolicy,
    pub credentials: CredentialMode,
    pub cache_key: CachePartitionKey,
    pub expires_at: Instant,
}
```

Aturan evaluasi (urutan): security (mixed content, scheme) → user exception → tracker blocklist → cookie policy → default allow. Tracker list di-bundle dan dapat diperbarui secara manual dengan paket bertanda tangan; tidak ada remote config tersembunyi. Event keputusan dicatat lokal dan ditampilkan di `about:privacy`.

**Referrer dan mixed content**

- Default referrer: `strict-origin-when-cross-origin`; mode strict: `no-referrer` lintas site.
- Active mixed content diblokir; passive mixed content diblokir di strict; upgrade HTTPS diutamakan.
- Redirect HTTPS → HTTP tidak diikuti secara diam-diam.

**Fingerprinting resistance**

```rust
pub struct FingerprintProfile {
    pub id: ProfileId,
    pub user_agent: String,
    pub platform: String,
    pub languages: Vec<String>,
    pub timezone: String,
    pub screen: ScreenMetrics,
    pub hardware_concurrency: u8,
    pub device_memory_gb: u8,
    pub canvas_mode: CanvasMode,
    pub webgl_mode: WebGlMode,
    pub font_set: FontSetId,
}
```

- Semua surface (UA, platform, language, timezone, screen, hardware concurrency, device memory, canvas, WebGL, font) membaca snapshot profil yang sama. Inkonsistensi antar-surface justru menciptakan fingerprint.
- Canvas: mode default `BlockReadback` atau deterministic noise per origin/sesi. WebGL: vendor/renderer generik, extension dibatasi; jika WebGL belum diimplementasikan, API tidak diekspos.
- Font: hanya font bundle; enumerasi font sistem tidak tersedia.
- Mode Standard mempertahankan nilai stabil; mode Strict dapat merandomisasi per sesi/site. Randomisasi harus deterministik dalam satu sesi agar tidak merusak situs.
- Ini mengurangi entropy, bukan menjamin anonimitas. Tor Browser tetap lebih kuat; klaim produk harus jujur.

**Permissions**

- Jenis: camera, microphone, geolocation, notifications, clipboard (read/write). Default deny untuk yang sensitif.
- Permission terikat pada `(top_level_site, origin, permission_type)`, memerlukan user gesture, dan dapat kedaluwarsa/dicabut.
- Prompt dirender browser UI, bukan renderer; menampilkan origin dan top-level site. Renderer tidak dapat memberikan izin kepada dirinya sendiri.
- Akses device dimediasi browser. Renderer menerima stream/data yang sudah diotorisasi, bukan handle device mentah. MVP boleh menolak camera/mic/geolocation sampai integrasi platform siap, asalkan antarmuka dan kebijakan sudah ada.
- Perubahan izin langsung berlaku: stream aktif dihentikan dan renderer diberi notifikasi.

**Telemetry dan transparansi**

- Tidak ada telemetry, analytics, crash upload otomatis, atau remote config.
- Log dan crash dump bersifat lokal; upload hanya opt-in eksplisit dengan preview dan sanitasi.
- `about:net` menampilkan koneksi aktif/recent, initiator, purpose, keputusan policy, dan byte; `about:privacy` menampilkan tracker yang diblokir, partition, permission, dan event.
- Daftar endpoint eksternal didokumentasikan di `docs/network-endpoints.md`. Startup tidak melakukan koneksi jaringan kecuali pengguna melakukan navigasi atau mengaktifkan update check.

### 3.11 Security architecture

**Trust boundaries**

| Boundary | Dari → Ke | Aturan |
|---|---|---|
| Web → Renderer | HTML/CSS/JS/image bytes → parser/DOM/JS | Semua input tidak tepercaya; parser harus aman terhadap malformed input; renderer disandbox |
| Renderer → Browser | IPC request → policy/authorization | Setiap pesan divalidasi; renderer identity dan site instance tidak dapat diklaim sendiri |
| Browser → Network | AuthorizedRequest → socket | Network menolak request tanpa authorization valid; tidak ada cookie/profile di network |
| Browser → GPU | CompositorFrame → rasterizer | Ukuran/offset shared memory divalidasi; GPU tidak menerima path/network handle |
| Network → Web | TLS/HTTP → internet | Certificate validation; tidak ada downgrade diam-diam; timeout dan batas response |
| UI → Renderer | Input event → document | Renderer tidak dapat menggambar chrome; prompt izin milik browser |

**Capability IPC**

Browser adalah satu-satunya penerbit capability. `RequestAuthorization`
(§3.10) adalah capability yang benar-benar diterbitkan dan diperiksa saat ini:
browser menerbitkannya setelah policy evaluation dan mengikatnya ke
`request_id`, partition, serta origin frame.

Token capability per-renderer (`RendererCapability`/`CapabilitySet`) pernah
ada sebagai tipe di `aegis-security`, tetapi dihapus karena tidak pernah
diterbitkan maupun ditegakkan — API yang mati seperti itu terbaca sebagai
perlindungan yang tidak ada. Enforcement kemampuan halaman saat ini bersifat
kontekstual di browser host (validasi wishes per halaman, lihat
`docs/security-policy.md` §4). Desain token hanya boleh diperkenalkan lagi
bersamaan dengan penerbitan dan validasinya.

Prinsip:

- Renderer tidak memiliki akses ambient. Tidak adanya capability berarti operasi ditolak.
- Capability terikat pada renderer/site instance dan kedaluwarsa. Browser memetakan `RequestId`/`StorageHandle` ke konteks otorisasi; renderer tidak dapat memalsukan konteks karena hanya memegang ID opaque.
- Shared memory dibuat browser/GPU dan dikirim sebagai handle; renderer tidak dapat meminta mapping memori arbitrer.
- Pesan IPC membawa `protocol_version`, `renderer_id`, dan `sequence`; browser membandingkan dengan identitas channel, bukan hanya field pesan.
- Jika validasi gagal: tutup channel, matikan renderer, catat security event. Browser tidak panic.

**Sandbox Linux**

| Platform | Renderer | Network | GPU |
|---|---|---|---|
| Linux | User/mount/PID/net namespace, `no_new_privs`, seccomp-bpf allowlist, rlimit/cgroup; hanya read-only font/resource bundle | Network namespace + syscall jaringan; tanpa mount profile | Akses `/dev/dri/renderD*`; tanpa network/FS profile |

- Sandbox memakai primitif kernel Linux dan harus diuji di distribusi yang didukung. Jika sandbox tidak dapat diterapkan pada release build, Aegis menolak memuat konten web (fail closed).
- `--no-sandbox` hanya tersedia di debug build dan menampilkan warning besar; tidak boleh ada di release.
- **Sudah ada** (`aegis_security::LinuxSandbox`, dipakai `aegis-page`): `no_new_privs`, seccomp-bpf allowlist, dan rlimit untuk renderer, dengan pipe stdin/stdout sebagai channel. Font sudah tertanam di binary, jadi renderer tidak membuka file. Namespace, cgroup, serta profil network dan GPU belum ada.
- Renderer tidak mendapat file descriptor warisan selain channel IPC dan resource read-only yang eksplisit.

**Resource limits**

- Renderer: batas memori proses, jumlah DOM node, kedalaman tree, ukuran stylesheet, jumlah rule, kedalaman layout, ukuran gambar, heap JS, waktu eksekusi script, dan queue IPC.
- Browser: batas ukuran pesan IPC, jumlah renderer, jumlah tab, dan panjang antrean request. Browser tidak boleh mengalokasikan memori berdasarkan panjang koleksi dari renderer tanpa validasi.
- Network: batas header, ukuran body per resource, jumlah koneksi, dan timeout.
- GPU: batas layer, tile, tekstur, dan ukuran shared memory.
- Pelanggaran limit menghasilkan error terstruktur atau penghentian renderer, bukan crash browser.

**Memory safety dan supply chain**

- `#![forbid(unsafe_code)]` untuk mayoritas crate. `unsafe` hanya di modul platform/shared memory dengan komentar `SAFETY:` dan review.
- Fuzz target: HTML tokenizer/parser, CSS parser, IPC decoder, display-list decoder, URL/scheme handling, storage migration.
- Dependency policy: lockfile committed, `cargo-deny` (license/duplicate/advisory), `cargo-audit`, minimal dependency, review untuk crate dengan `unsafe` atau maintenance rendah.
- Build release dengan code signing platform; update package bertanda tangan. Reproducible build adalah target, bukan jaminan awal.

**Ringkasan threat model**

| Ancaman | Dampak | Mitigasi utama |
|---|---|---|
| Konten web mengeksploitasi parser/layout/JS | Renderer compromise | Rust memory safety, fuzzing, sandbox, resource limit, process isolation |
| Renderer compromise menyalahgunakan IPC | Cross-site data access, UI spoofing | Capability IPC, validasi origin/site di browser, chrome milik browser, OOPIF |
| Jaringan menyerang TLS/DNS | Intersepsi, downgrade | Rustls validation, HTTPS upgrade, no silent downgrade, DoH opsional |
| Local attacker membaca profile | Data pribadi bocor | Permission OS, enkripsi at-rest target, redaksi log, secure deletion |
| Dependency berbahaya | Supply-chain compromise | Audit, lockfile, minimal deps, review `unsafe` |
| Fingerprinting/cross-site linkage | Privasi berkurang | Partitioning, tracker blocking, fingerprint profile, connection/cache partitioning |
| DoS via input besar | UI freeze/crash | Limit, streaming, timeout, process kill |
| GPU compromise | Pixel/data leakage, UI spoofing | Sandbox GPU, validasi shared memory, komposisi akhir di browser |

### 3.12 IPC contracts dan tipe kunci

```rust
pub enum BrowserToRenderer {
    CommitNavigation(CommitNavigation),
    ResourceChunk { request_id: RequestId, data: Bytes, end: bool },
    PermissionChanged { permission: PermissionType, state: PermissionState },
    BeginFrame { frame_id: FrameId, deadline: Instant },
    Shutdown,
}

pub enum RendererToBrowser {
    RequestResource(ResourceRequest),
    StorageOp(StorageRequest),
    RequestPermission(PermissionRequest),
    CommitFrame(CompositorFrameMeta),
    ConsoleMessage(ConsoleMessage),
}
```

**Framing dan versioning**

- `aegis-ipc` memakai frame length-prefixed dengan batas ukuran. Codec awal: Serde + binary codec (mis. `postcard`); codec berada di balik trait agar bisa diganti.
- Semua proses dijalankan dari build yang sama; handshake memeriksa `protocol_version`. Kompatibilitas lintas versi tidak menjadi target MVP. Jika nanti dibutuhkan, pesan harus berevolusi dengan field opsional/versioned enum, bukan mengubah arti field lama.
- Deserialisasi wajib bounded: panjang string/vec divalidasi sebelum alokasi; enum unknown ditolak; tidak ada path, pointer, atau file descriptor mentah di payload.
- Transport: socketpair/pipe per proses. Implementasinya `UnixStream`/`socketpair`. Tidak ada listening socket yang dapat diakses proses lain.
- Shared memory dipakai untuk frame/tile dan payload besar. Metadata divalidasi browser/GPU; region dipetakan read-only bila hanya dibaca. Siklus hidup buffer memakai ID + ack, bukan asumsi urutan.

### 3.13 Desktop shell dan komposisi

- `apps/aegis-desktop` adalah binary browser process. Untuk MVP, UI dan Browser Core berjalan di OS process yang sama; keduanya sama-sama trusted. Ini menghindari IPC UI yang belum perlu. Pemisahan process UI dapat dipertimbangkan jika crash isolation UI menjadi requirement.
- `processes/browser` mengekspos `BrowserRuntime` sebagai library; desktop app mengombinasikannya dengan winit/egui/wgpu.
- **Chrome adalah milik browser:** address bar, tab strip, permission prompt, certificate error, dan crash page dirender browser, bukan renderer. Renderer tidak boleh menggambar overlay di atas chrome.
- **Komposisi akhir di browser:** GPU process merasterisasi konten web menjadi texture; browser mengombinasikan texture tersebut dengan UI tepercaya dan mem-presentasikan ke window. Ini mencegah GPU process yang dikompromikan memalsukan chrome. Biayanya satu langkah komposisi tambahan dan dua konteks GPU (UI dan web); trade-off ini diterima untuk integritas UI.
- Input (keyboard/mouse/touch) diterima winit di browser, lalu dirutekan ke renderer/GPU sesuai hit-test dan state. Renderer mengembalikan handled/scroll/IME update; browser tetap memegang kontrol atas shortcut chrome.
- Address bar menampilkan origin/registrable domain secara jelas, menangani IDN/homograph, dan menyaring control/bidi character dari title/URL. URL yang ditampilkan tidak boleh menyesatkan.
- Aksesibilitas dan IME lanjutan belum dirancang rinci; ini open question karena browser desktop yang serius memerlukannya.

### 3.14 Key runtime flows

**Navigasi dan subresource**

```mermaid
sequenceDiagram
    participant U as User
    participant B as Browser
    participant P as Privacy Core
    participant S as Storage
    participant N as Network
    participant R as Renderer
    participant G as GPU

    U->>B: Navigate(URL)
    B->>B: Resolve site, pilih SiteInstance
    B->>P: Evaluate main request
    P-->>B: Allow + partition + header policy
    B->>S: Load cookies
    S-->>B: Cookie header
    B->>N: AuthorizedRequest
    N->>N: DNS + TLS + HTTP
    N-->>B: Response headers + body stream
    B->>R: CommitNavigation
    R->>R: Parse HTML, build DOM
    R->>B: RequestResource(subresource)
    B->>P: Evaluate subresource
    P-->>B: Allow/Block
    B->>N: AuthorizedRequest (jika allow)
    N-->>B: Body chunks
    B-->>R: ResourceChunk
    R->>R: Style, layout, paint
    R->>B: CompositorFrame
    B->>G: Validated frame
    G-->>B: Rasterized textures
    B->>B: Composite UI + web content
```

**Permission**

```mermaid
sequenceDiagram
    participant R as Renderer
    participant B as Browser
    participant U as User
    R->>B: RequestPermission(camera, frame_id)
    B->>B: Validasi origin/site + user gesture
    B->>U: Prompt tepercaya
    U-->>B: Deny / Allow once / Allow
    B->>B: Simpan keputusan + issue capability kedaluwarsa
    B-->>R: PermissionResult
```

**Renderer crash**

1. Browser mendeteksi channel tertutup atau proses keluar.
2. Tab ditandai crashed; browser menampilkan crash page lokal.
3. Tab lain dan UI tetap berjalan.
4. Reload membuat renderer baru dengan site instance yang sama; state dokumen hilang.
5. Jika crash berulang melewati batas, reload otomatis dinonaktifkan dan pengguna diberi opsi.

### 3.15 Deployment view

| Binary | Proses | Dibangun dari |
|---|---|---|
| `aegis-desktop` | Browser + UI | `apps/aegis-desktop`, `processes/browser` |
| `aegis-renderer` | Renderer | `processes/renderer`, `aegis-renderer` |
| `aegis-network` | Network | `processes/network`, `aegis-network` |
| `aegis-gpu` | GPU | `processes/gpu`, `aegis-compositor`, wgpu |

- Browser meluncurkan child process dengan argumen minimum: process type, IPC handle, site instance, sandbox profile, dan resource limit. Tidak ada argumen rahasia di command line.
- Semua binary berasal dari build yang sama dan ditandatangani. Handshake versi dilakukan sebelum pesan pertama.
- **Startup path:** UI tampil lebih dulu; profile DB dibuka asinkron; renderer/GPU di-spawn on demand; tidak ada koneksi jaringan saat startup. Ini jalur utama untuk target startup < 3 detik dan harus diukur, bukan diasumsikan.
- **Frame path:** renderer menghasilkan frame hanya saat dirty; browser menjadwalkan `BeginFrame`; GPU merasterisasi; browser mengomposisikan UI + konten. Hindari salinan body/frame yang tidak perlu dan ukur setiap IPC hop.
- MVP dapat menjalankan renderer in-process di belakang feature flag untuk development. Build release tetap harus melalui process split dan sandbox sebelum diklaim aman.

---

## 4. Data and Consistency

### 4.1 Source of truth dan ownership

| Data | Owner | Storage | Catatan |
|---|---|---|---|
| Cookie | Browser (Storage Service) | SQLite, partition key | Network tidak menyimpan cookie |
| localStorage/IndexedDB | Browser (Storage Service) | SQLite, partition key | Renderer hanya via IPC |
| Permission | Browser | SQLite, origin + top-level site | Berbasis waktu dan dapat dicabut |
| History/session | Browser | SQLite | Sensitif; dapat dihapus per site |
| Privacy event | Browser | SQLite/ring buffer | Metadata saja; redaksi query |
| HTTP cache | Network | Memory (MVP) | Partition key; disk cache nanti |
| Dokumen/DOM | Renderer | Memory | Hilang saat renderer mati |
| GPU texture/tile | GPU | GPU/shared memory | Sementara; tidak persisten |

### 4.2 Consistency requirements

- Operasi storage satu partition bersifat serial dan transaksional; tidak ada transaksi lintas partition.
- Cookie write dan permission write harus durable sebelum response/izin dianggap sukses.
- Cache bersifat eventual; cache miss bukan error.
- History dan privacy event boleh eventual; kehilangan event terakhir tidak boleh merusak browser.
- Session restore boleh kehilangan state tab background yang di-evict; data persisten tidak boleh hilang.

### 4.3 Transaction boundaries dan migrasi

- Satu operasi storage = satu transaksi SQLite singkat. Tidak ada transaksi panjang yang menahan lock saat menunggu IPC.
- Migrasi schema forward-only, dijalankan saat startup dengan backup file. Jika migrasi gagal, DB lama dipertahankan dan browser masuk mode aman/read-only dengan notifikasi.
- Tidak ada backfill lintas proses. Data baru ditulis dengan schema baru; data lama dibaca dengan adaptor bila perlu.

### 4.4 Retention dan privacy

- Default retention: history dan privacy event dibatasi (mis. 90 hari) dan dapat diubah; cache mengikuti kebijakan.
- Clear-on-exit, delete-per-site, dan delete-per-partition tersedia.
- Log tidak menyimpan body, cookie value, atau query string secara default. Diagnostic export memerlukan persetujuan pengguna dan menampilkan preview.

---

## 5. Security and Failure Handling

### 5.1 Authorization

- Browser memetakan setiap frame ke origin/site yang sudah di-commit. Renderer tidak dapat mengklaim origin lain.
- Storage request divalidasi terhadap `(renderer site instance, frame origin, partition key)`.
- Network request memerlukan `RequestAuthorization` yang belum kedaluwarsa dan cocok dengan request.
- Permission memerlukan user gesture dan keputusan browser; renderer tidak dapat memberi izin.
- GPU frame hanya diterima dari renderer/site instance yang valid dan ukuran buffer yang sesuai.

### 5.2 Sensitive data

- Cookie, token, history, permission, dan encryption key tidak boleh muncul di log, crash dump default, atau pesan error ke renderer.
- Error ke renderer memakai kode terstruktur, bukan detail internal/filesystem.
- Crash dump bersifat lokal; upload opt-in; sanitasi sebelum upload.
- Clipboard dan device data hanya melalui browser dengan izin eksplisit.

### 5.3 Dependency failure behavior

| Kegagalan | Perilaku |
|---|---|
| Renderer crash | Tab crash page; reload; tab lain aman |
| Renderer hang | Watchdog; kill; reload; UI tetap responsif |
| Network crash | Request pending gagal; network restart; user dapat retry |
| GPU crash | GPU restart; re-rasterize; fallback software; UI tetap |
| Storage corrupt | Karantina DB; recreate; notifikasi; browser tetap jalan |
| Disk penuh | Write gagal dengan error; mode read-only; tidak ada korupsi diam-diam |
| TLS error | Halaman error; tidak ada bypass diam-diam |
| IPC malformed | Tutup channel; matikan renderer; log security event |
| Sandbox gagal | Fail closed; konten web tidak dimuat |

### 5.4 Retry, timeout, idempotency

- Connect/TLS/header/body timeout eksplisit; tidak ada operasi jaringan tanpa timeout.
- Retry terbatas untuk GET/HEAD; POST tidak di-retry otomatis.
- Cancellation bersifat idempoten dan aman dipanggil berulang.
- Renderer restart tidak boleh menggandakan efek samping (form submit, permission grant).

### 5.5 Audit dan incident

- Security event lokal: sandbox failure, IPC validation failure, certificate error, permission change, storage corruption.
- Privacy event lokal: request blocked, cookie blocked, fingerprint mitigation.
- Tidak ada pengiriman otomatis. Pengguna dapat mengekspor diagnostic bundle secara manual.
- Runbook insiden ada di §9.

---

## 6. Options and Trade-offs

| Keputusan | Opsi | Benefits | Costs/risks | Dipilih bila |
|---|---|---|---|---|
| Model proses | A. Single-process MVP | Cepat dikembangkan; debugging mudah; tidak ada IPC | Tidak ada isolasi; satu crash mematikan semua; tidak memenuhi security target | Hanya untuk prototipe awal di luar release |
| | B. Multiprocess target, split bertahap | Kecepatan awal + target keamanan; migrasi terkendali | Butuh disiplin interface; ada dua mode yang harus diuji | **Direkomendasikan** |
| | C. Multiprocess penuh sejak hari pertama | Isolasi awal; memaksa kontrak | Memperlambat engine; banyak pekerjaan platform sebelum rendering terbukti | Jika tim besar dan security milestone paling awal |
| Granularitas renderer | Per tab | Sederhana; process count rendah | Cross-site iframe tidak terisolasi; tab cross-site berbagi proses | MVP awal |
| | Per site instance (top-level) | Site isolation dasar; cocok untuk target | Process count lebih tinggi; perlu process swap | **Target minimum** |
| | Per site instance + OOPIF | Isolasi cross-site frame | Kompleks: frame routing, input, focus, IPC | Setelah M5, sebelum klaim keamanan penuh |
| UI process | Sama dengan browser process | Tidak ada IPC UI; latency rendah; chrome trusted | UI crash = browser crash; sulit isolasi UI | **MVP** |
| | Process UI terpisah | Crash isolation; UI dapat di-restart | IPC input/compositor; complexity | Jika reliability UI menjadi requirement |
| Storage | Service di browser process | Transaksi mudah; tidak ada IPC storage tambahan | Browser process memegang data sensitif; disk I/O perlu thread khusus | **MVP dan target awal** |
| | Process storage terpisah | Isolasi data; crash isolation | IPC tambahan; latency; operasional lebih rumit | Jika volume data/konkurensi meningkat |
| Network request | Browser-brokered capability | Policy konsisten; renderer tidak punya socket; cookie aman | Browser menjadi data pump; latency | **Direkomendasikan** |
| | Renderer punya socket + policy proxy | Throughput lebih tinggi | Renderer compromise = network access; sulit diaudit | Tidak disarankan |
| Redirect | Browser-mediated per hop | Policy dievaluasi setiap hop | Round-trip tambahan | **MVP** |
| | Network follow redirect | Latency lebih rendah | Policy bisa terlewat; cookie/header sulit dikontrol | Setelah ada mekanisme otorisasi chain |
| Cache | Memory-only | Privasi/deletion sederhana; tidak ada data disk | Performa lintas sesi lebih rendah | **MVP** |
| | Disk cache terpartisi | Performa lebih baik | Enkripsi, deletion, corruption, partition key | Setelah storage encryption jelas |
| JS runtime | Boa | Ringan, Rust-native, sesuai PRD | Performa/kompatibilitas lebih rendah; bukan security boundary | **Awal** |
| | V8/QuickJS | Kompatibilitas/performa | Dependency besar/C++; PRD memilih Boa | Jika Boa menjadi blocker kompatibilitas |
| Text shaping | Library pendukung (`fontdb`/`rustybuzz`/`swash`) | Shaping akurat; fokus pada layout engine | Dependency tambahan; perlu audit | **Direkomendasikan** |
| | Implementasi dari nol | Kontrol penuh | Biaya sangat besar; risiko compatibility | Jika "from scratch" dimaknai ketat |
| Sandbox | OS primitive + wrapper kecil | Tidak ada framework besar; kontrol | Pekerjaan platform besar; mudah salah | **Direkomendasikan** |
| | Framework sandbox pihak ketiga | Lebih cepat | Dependency/opini; mungkin tidak cocok | Jika terbukti mengurangi risiko |
| Tracker list | Bundled + update manual bertanda tangan | Tidak ada remote config; dapat diaudit | Update tidak otomatis | **Direkomendasikan** |
| | Remote update otomatis | Selalu baru | Bertentangan dengan FR-PRIVACY-030; butuh kepercayaan server | Tidak untuk MVP |
| Enkripsi at-rest | OS permission + FDE | Sederhana | Tidak memenuhi target enkripsi | MVP sementara |
| | SQLCipher | Teruji | Dependency; key management | Jika ingin cepat |
| | Per-partition DEK + crypto-erasure | Deletion kuat; isolasi | Kompleks; key management | **Target jangka panjang** |
| Komposisi akhir | Browser | Chrome tidak dapat dipalsukan GPU | Dua konteks GPU; satu copy tambahan | **Direkomendasikan** |
| | GPU process | Lebih efisien | GPU compromise dapat memalsukan UI | Jika performa terbukti bottleneck |
| UI toolkit | egui | Cepat untuk chrome; integrasi wgpu | Bukan native look; dependency | **MVP** |
| | iced/custom | Kontrol penuh | Biaya UI besar | Jika produk menuntut UI khusus |

---

## 7. Recommendation

### 7.1 Rekomendasi utama

Gunakan **modular monolith yang siap diproses**, lalu pecah proses secara bertahap:

1. **Fase engine (M1–M3):** renderer berjalan in-process atau satu proses per tab. Fokus pada HTML/DOM/CSS/layout/paint dan test corpus. Kontrak IPC sudah didefinisikan, tetapi belum menjadi batas keamanan.
2. **Fase interaktif (M4):** network process dipisahkan; semua request melalui browser broker; JS/WebAPI dan HTTP/HTTPS diuji dengan local test server.
3. **Fase privasi (M4–M5):** storage service, partitioning, tracker policy, permission manager; privacy tests menjadi gate.
4. **Fase keamanan (M5–M6):** renderer per site instance, sandbox per platform, capability IPC, crash recovery, OOPIF jika scope memungkinkan. Baru setelah ini klaim SEC-001/002 dapat dibuat.
5. **Fase alpha (M6):** desktop UI, tab/navigation, permission prompts, packaging, audit.

### 7.2 Mengapa desain ini cocok

- Menghormati constraint PRD: Rust, komponen inti independen, library eksternal hanya untuk fungsi pendukung.
- Menempatkan policy di satu tempat (browser) sehingga privasi tidak bergantung pada kerapuhan renderer.
- Memisahkan data ownership dengan jelas: renderer tidak pernah memiliki cookie/profile; network tidak memiliki cookie; storage tidak pernah diekspos ke renderer.
- Tidak menambah proses yang belum memberi nilai. Privacy Core dan Security Layer tetap modul, bukan service.
- Memberi jalur evoluasi yang jelas dari prototipe ke arsitektur keamanan tanpa rewrite.

### 7.3 Yang tidak diselesaikan desain ini

- **Bukan jaminan anonimitas.** Fingerprinting resistance bersifat mengurangi entropy; bukan Tor.
- **Site isolation penuh belum ada sampai OOPIF.** Selama cross-site iframe berada di renderer yang sama, renderer yang dikompromikan dapat membaca DOM iframe tersebut. Ini risiko residual yang harus dinyatakan jujur.
- **Boa bukan security boundary.** Sandbox renderer adalah batas sebenarnya.
- **Enkripsi at-rest belum selesai di MVP.** Skema disiapkan untuk crypto-erasure, tetapi implementasi dan key management adalah pekerjaan terpisah.
- **Web compatibility akan rendah pada awalnya.** WPT subset dan html5lib tests adalah target realistis, bukan full compatibility.
- **Sandbox Linux bergantung pada konfigurasi kernel.** Dukungan user namespace berbeda antar-distribusi dan harus divalidasi; fail-closed dapat mengurangi environment yang didukung.
- **Revocation TLS belum diselesaikan.** Perlu keputusan threat model.
- **Aksesibilitas/IME belum dirancang rinci.** Browser desktop yang serius memerlukannya; ini harus masuk roadmap sebelum alpha.

### 7.4 Kondisi untuk revisit

- Jika benchmark menunjukkan browser-brokered request menjadi bottleneck utama, pertimbangkan direct authorized channel renderer↔network dengan capability.
- Jika OOPIF membuat process count/memory tidak terkendali, pertimbangkan process sharing per site group dengan batas jelas.
- Jika Boa gagal pada subset Test262 yang ditargetkan atau performa JS tidak dapat diterima, evaluasi runtime lain melalui trait `ScriptEngine` yang tipis.
- Jika sandbox platform tidak stabil, pertimbangkan framework sandbox yang diaudit, tetapi jangan turunkan standar fail-closed.
- Jika enkripsi at-rest menjadi blocker release, prioritaskan per-partition DEK + crypto-erasure atau SQLCipher.

---

## 8. Incremental Implementation Plan

### 8.1 Tahapan

| Fase | Perubahan | Deliverable | Validasi | Rollback/mitigasi |
|---|---|---|---|---|
| 0. Fondasi | Workspace, `aegis-core`, `aegis-ipc`, CI, dependency policy, corpus, fuzz harness | Build kosong yang lolos CI | `cargo test`, `clippy`, `deny`, dependency graph check | Revert commit; belum ada data |
| 1. Core + HTML + DOM (M1) | Parser incremental, arena DOM, event target dasar | Halaman HTML dapat diparsing menjadi DOM | html5lib subset, malformed corpus, fuzz, tree invariant | Feature flag parser lama bila ada; tidak ada data persisten |
| 2. CSS + Style (M2) | CSS tokenizer/parser, selector matching, cascade, computed style | HTML + CSS dapat dirender menjadi styled tree | WPT CSS subset, golden computed style, fuzz | Feature flag style engine; fallback UA style minimal |
| 3. Layout + Paint (M3) | Block/inline layout, text measurement, display list, software rasterizer, wgpu | Halaman dapat ditampilkan dan di-scroll | Golden layout/screenshot, benchmark, fuzz display list | Fallback software renderer; GPU flag off |
| 4. JS + Networking (M4) | Boa, WebAPI dasar, network process, browser broker, TLS | Halaman interaktif dapat memuat resource HTTP/HTTPS | Test262 subset, local test server, TLS/cert tests, CORS tests | Flag `network_process`; fallback in-process network untuk dev |
| 5. Storage + Privacy (M4–M5) | SQLite storage, cookie jar, partitioning, tracker policy, permissions | Data terpartisi; tracker diblokir; izin dapat diberikan/dicabut | Partitioning integration, privacy corpus, permission tests, corruption tests | Flag policy per rule; user exception; DB backup |
| 6. Security + Multiprocess (M5) | Renderer per site instance, sandbox, capability IPC, crash recovery, OOPIF jika siap | Renderer terisolasi; crash recovery | Sandbox escape tests, IPC fuzz, capability tests, crash injection | Flag `in_process_renderer` untuk dev; release fail-closed |
| 7. Desktop Alpha (M6) | Tab, address bar, history, settings, permission prompts, packaging | Browser desktop dapat digunakan terbatas | Manual E2E, accessibility smoke, packaging tests | Previous installer; profile migration backup |
| 8. Hardening | Compatibility, performance, fuzzing, audit, dependency review | Release candidate | WPT subset, benchmark, audit, fuzz soak | Rollback release; feature flags |

### 8.2 Urutan kerja per crate

1. `aegis-core` + `aegis-ipc` + `aegis-security` skeleton.
2. `aegis-dom` → `aegis-html`.
3. `aegis-css` → `aegis-style`.
4. `aegis-layout` → `aegis-compositor` → software paint.
5. `aegis-js` → `aegis-webapi`.
6. `aegis-network` (network process).
7. `aegis-storage` → `aegis-privacy`.
8. `aegis-renderer` orchestration + process binaries.
9. `apps/aegis-desktop` UI.

Dependency direction harus tetap: parser tidak menunggu network; network tidak menunggu renderer; privacy tidak menunggu UI.

### 8.3 Strategi verifikasi

| Layer | Verifikasi |
|---|---|
| Unit | Parser token, DOM invariant, selector specificity, layout box, IPC codec |
| Integration | Navigasi lokal, subresource, redirect, cookie/partition, permission, renderer crash |
| Compatibility | html5lib tests, WPT subset, Test262 subset |
| Security | Sandbox forbidden-operation tests, IPC malformed/fuzz, capability bypass tests, TLS invalid cert tests |
| Privacy | Tracker corpus, partitioning isolation, fingerprint surface consistency, no-telemetry audit |
| Performance | Startup, simple HTML, layout/paint, memory per page; benchmark di perangkat referensi |
| Fuzzing | HTML, CSS, IPC, display list, URL, storage migration |

Gate CI minimal: `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, `cargo deny check`, dependency graph allowlist, fuzz smoke, dan benchmark regression untuk jalur kritis.

---

## 9. Operations

### 9.1 Logs, metrics, traces

- `tracing` dengan structured field dan correlation ID (`navigation_id`, `request_id`, `renderer_id`). Setiap proses menulis log lokal dengan rotasi.
- Default redaction: query string, cookie, token, header sensitif, dan isi storage tidak dicatat.
- Metrics lokal: request diblokir, request diizinkan, partition count, permission decision, renderer crash, GPU fallback, storage error. Ditampilkan di `about:diagnostics`; tidak dikirim keluar.
- Trace lokal opsional untuk debugging; off by default; tidak ada export jaringan otomatis.

### 9.2 Alerts dan gate

Karena ini aplikasi desktop, tidak ada alert server. Gate operasional:

- CI failure, fuzz crash, dependency advisory, dan benchmark regression menghalangi merge/release.
- Security audit dan privacy audit sebelum alpha.
- Crash rate dan memory usage dipantau secara lokal pada build uji.

### 9.3 Deployment dan rollout

- Installer per platform ditandatangani. Browser dan child process harus dari versi yang sama.
- Update check bersifat eksplisit dan terdokumentasi; tidak ada silent update channel atau remote config.
- Rollback: installer versi sebelumnya; profile migration menyimpan backup. Jika migrasi gagal, browser masuk mode aman.
- Release channel awal: experimental/alpha, bukan daily driver.

### 9.4 Backup dan recovery

- Profile DB di-backup sebelum migrasi schema.
- DB korup dikarantina, bukan dihapus diam-diam; pengguna dapat mengekspor data yang masih terbaca.
- Session restore memulihkan tab; data persisten tidak bergantung pada session.
- Safe mode: GPU off, JS off, atau profile sementara untuk diagnosis.

### 9.5 Runbook yang dibutuhkan

- Renderer crash loop.
- GPU crash/fallback.
- Storage corruption/migration failure.
- Sandbox unavailable/fail-closed.
- Certificate error dan mixed content.
- Network process crash.
- Permission revocation saat stream aktif.
- Diagnostic bundle export dengan redaksi.

### 9.6 Dokumen yang harus menyertai implementasi

- `docs/threat-model.md`: aset, aktor, trust boundary, skenario serangan, dan residual risk.
- `docs/privacy-model.md`: definisi partition, fingerprint profile, permission policy, dan event privacy.
- `docs/security-policy.md`: aturan `unsafe`, dependency review, sandbox policy, dan disclosure process.
- `docs/network-endpoints.md`: setiap koneksi eksternal, tujuan, pemicu, dan cara menonaktifkannya.
- `docs/adr/`: keputusan arsitektur durable dengan format ADR.

---

## 10. Assumptions, Risks, and Open Questions

### 10.1 Fakta terverifikasi

- Hanya `PRD.md` yang ada; belum ada kode/CI/docs lain.
- PRD menetapkan Rust, Boa, Hyper, Rustls, `url`, wgpu, winit, SQLite, Serde, tracing, thiserror, cargo-fuzz.
- PRD menempatkan multiprocess/security pada Phase 6, sehingga MVP sebelum itu belum memenuhi klaim keamanan penuh.
- PRD melarang telemetry default, remote config tersembunyi, dan koneksi eksternal tanpa dokumentasi.

### 10.2 Asumsi

1. Tim kecil; MVP harus sempit (block/inline, CSS dasar, JS dasar, HTTP/HTTPS, cookie, partitioning, tracker blocking, permission dasar).
2. UI toolkit boleh memakai library eksternal (egui) karena bukan diferensiasi engine.
3. Text shaping boleh memakai `fontdb`/`rustybuzz`/`swash`; line breaking dan box layout tetap custom.
4. UI dan browser core berada di OS process yang sama untuk MVP.
5. Satu network process dan satu GPU process per sesi; satu renderer per site instance pada target.
6. HTTP cache MVP hanya di memori; disk cache ditunda.
7. Enkripsi at-rest belum diimplementasikan di MVP; desain disiapkan untuk crypto-erasure.
8. Tracker list di-bundle; update manual bertanda tangan; tidak ada remote config.
9. TLS standard memakai platform trust store; strict dapat memakai bundled roots.
10. OOPIF ditunda; full site isolation baru diklaim setelah selesai.
11. Boa bukan security boundary; sandbox renderer adalah boundary.

### 10.3 Risiko

| Risiko | Dampak | Mitigasi |
|---|---|---|
| Scope terlalu besar | Critical | MVP sempit; milestone gate; tunda flex/grid/OOPIF/disk cache |
| Web compatibility rendah | High | WPT subset, html5lib, prioritas halaman umum; jangan klaim full compatibility |
| Boa tidak memadai | High | Ukur Test262/performa; isolasi runtime; trait tipis untuk evaluasi runtime lain |
| Sandbox platform gagal | Critical | Fail closed; uji di Linux; audit; jangan release tanpa sandbox |
| Fingerprinting tetap mungkin | High | Uji konsistensi surface; jangan klaim anonimitas; dokumentasikan residual risk |
| Enkripsi at-rest tertunda | High | Skema key siap; prioritaskan sebelum alpha jika data sensitif |
| Dependency vulnerability | High | `cargo-deny`/audit; minimal deps; review `unsafe`; lockfile |
| Renderer compromise | Critical | Capability IPC, sandbox, site isolation, OOPIF, fuzzing |
| GPU/network compromise | High | Sandbox, validasi shared memory, komposisi akhir di browser |
| Performance buruk | High | Benchmark sejak Phase 3; profiling; hindari IPC hop yang tidak perlu |
| Tim terlalu kecil | High | Prioritaskan M1–M4; alpha terbatas; hentikan fitur non-kritis |

### 10.4 Open questions yang dapat mengubah desain

1. **Text shaping:** Apakah `rustybuzz`/`fontdb`/`swash` dapat diterima sebagai library pendukung? Jika tidak, scope text rendering dan jadwal berubah signifikan.
2. **OOPIF:** Apakah cross-site iframe harus terisolasi sejak alpha? Jika ya, Phase 6 membesar dan MVP harus menunggu.
3. **Enkripsi at-rest:** SQLCipher atau per-partition DEK + crypto-erasure? Ini memengaruhi schema, dependency, dan key management.
4. **UI toolkit:** egui, iced, atau custom? Memengaruhi dependency dan tampilan/aksesibilitas.
5. **Tracker list:** mekanisme update? Daftar awal ditulis sendiri untuk proyek ini, jadi tidak terikat lisensi daftar lain. Memengaruhi privacy core dan transparency.
6. **Disk cache:** Apakah diperlukan untuk target performa MVP? Jika ya, partitioning/deletion/enkripsi cache harus lebih awal.
7. **Reference hardware:** Perangkat apa yang dipakai untuk target startup/render? Tanpa ini, benchmark tidak dapat diinterpretasikan.
8. **Canvas/WebGL:** Diimplementasikan atau distub dengan proteksi fingerprint? Memengaruhi GPU scope dan test privasi.
9. **Sandbox matrix:** Apakah Linux tanpa user namespace didukung? Fail-closed policy harus disepakati.
10. **Aksesibilitas/IME:** Apakah alpha harus mendukung screen reader dan IME? Jika ya, perlu bridge aksesibilitas di browser process.
11. **Certificate revocation:** Strategi apa yang dipakai? Ini risiko keamanan yang belum tertutup.
12. **Process UI:** Apakah UI perlu proses terpisah untuk crash isolation? Jika ya, IPC UI/compositor harus dirancang lebih awal.

---

## Appendix A — Requirement Traceability

| Requirement | Komponen/crate | Verifikasi utama |
|---|---|---|
| FR-HTML-001..008 | `aegis-html`, `aegis-dom` | html5lib subset, malformed corpus, fuzz, DOM invariant |
| FR-DOM-001..007 | `aegis-dom`, `aegis-webapi` | Unit tree/mutation/event, Miri/unsafe audit, binding tests |
| FR-CSS-001..008 | `aegis-css`, `aegis-style` | WPT CSS subset, golden computed style, fuzz |
| FR-LAYOUT-001..008 | `aegis-layout`, `aegis-compositor` | Golden layout/screenshot, scroll tests, invalidation tests |
| FR-JS-001..007 | `aegis-js`, `aegis-webapi` | Test262 subset, event loop tests, resource limit tests, sandbox tests |
| FR-NET-001..010 | `aegis-network`, browser broker | Local test server, TLS/cert tests, redirect/CORS tests, policy integration |
| FR-STORAGE-001..007 | `aegis-storage` | Partition isolation, deletion, corruption, profile isolation, migration |
| FR-PRIVACY-001..007 | `aegis-privacy`, network/browser | Tracker corpus, referrer/mixed content tests, event log tests |
| FR-PRIVACY-008..012 | `aegis-storage`, browser | Partitioning integration, cross-partition denial, per-site delete |
| FR-PRIVACY-013..019 | `aegis-privacy`, `aegis-webapi`, GPU | Fingerprint surface consistency, canvas/WebGL/font tests |
| FR-PRIVACY-020..026 | Browser PermissionManager | Grant/deny/expire/revoke, origin binding, UI prompt tests |
| FR-PRIVACY-027..031 | Whole system | No-telemetry audit, endpoint documentation, startup network test |
| SEC-001..006 | Process binaries, `aegis-security` | Sandbox tests, IPC fuzz, crash injection, resource limit tests |
| SEC-007..011 | Workspace-wide | `unsafe` policy, fuzz, input validation, `cargo-deny`/audit |
| SEC-012..016 | Storage/network | File permission, deletion, TLS validation, encryption plan |
| NFR performance | Renderer/network/GPU | Benchmark harness, profiling, regression gate |
| NFR reliability | Process/storage/network | Crash/corruption/timeout tests |
| NFR portability | CI | Linux build and tests |
| NFR maintainability | Workspace | Dependency graph check, docs, CI, audit |

---

## Appendix B — Architecture Decision Log

| ID | Keputusan | Status | Revisit jika |
|---|---|---|---|
| ADR-001 | Browser process adalah satu-satunya policy decision point; renderer untrusted | Proposed | Ada kebutuhan policy yang tidak dapat dipusatkan |
| ADR-002 | Privacy Core dan Security Layer adalah modul, bukan proses | Proposed | Ada kebutuhan isolasi/update independen |
| ADR-003 | Multiprocess target, split bertahap; in-process untuk M1–M3 | Proposed | Security milestone harus lebih awal |
| ADR-004 | Satu renderer per site instance; OOPIF menyusul | Proposed | Cross-site iframe harus terisolasi sejak alpha |
| ADR-005 | Browser-brokered network request dengan capability | Proposed | Benchmark menunjukkan bottleneck dan direct channel aman |
| ADR-006 | Cookie dimiliki browser; network tidak menyimpan cookie | Proposed | Tidak ada |
| ADR-007 | Text shaping memakai library pendukung; box/line layout custom | Proposed | "From scratch" dimaknai ketat |
| ADR-008 | GPU merasterisasi, browser melakukan komposisi akhir | Proposed | Performa komposisi menjadi bottleneck |
| ADR-009 | Cache MVP memory-only, terpartisi | Proposed | Disk cache dibutuhkan untuk target performa |
| ADR-010 | Enkripsi at-rest ditunda; skema disiapkan untuk crypto-erasure | Proposed | Alpha membutuhkan data sensitif at-rest |
| ADR-011 | Tracker list bundled, update manual bertanda tangan | Proposed | Ada mekanisme update yang tetap auditable |
| ADR-012 | Fail closed jika sandbox tidak tersedia | Proposed | Platform target tidak mendukung sandbox |

---

## Appendix C — Glossary

- **Site:** scheme + registrable domain (eTLD+1); unit isolasi proses dan partisi.
- **Origin:** scheme + host + port; unit same-origin policy dan permission.
- **Partition key:** `(top_level_site, origin)`; kunci storage untuk mencegah cross-site tracking.
- **PDP/PEP:** Policy Decision Point (browser) / Policy Enforcement Point (network, storage, renderer, GPU).
- **Capability:** hak eksplisit dan terbatas yang diberikan browser kepada proses lain.
- **OOPIF:** Out-of-Process Iframe; iframe cross-site dijalankan di renderer terpisah.
- **Crypto-erasure:** penghapusan data dengan menghapus kunci enkripsi, bukan menimpa byte.
- **WPT:** Web Platform Tests.
- **PSL:** Public Suffix List; dasar perhitungan eTLD+1.

---

**Akhir dokumen.** Dokumen ini adalah usulan arsitektur. Perubahan berikutnya harus dicatat sebagai ADR dan disertai alasan, trade-off, serta kondisi revisit.
