# Aegis Network Endpoints

Dokumen ini mencatat setiap koneksi jaringan yang dapat dilakukan browser di luar koneksi yang diminta langsung oleh pengguna.

## Saat ini (Phase 1)

Tidak ada koneksi jaringan. Workspace baru berisi library inti, DOM, dan
parser HTML; belum ada networking engine atau binary browser.

## Rencana

| Endpoint | Tujuan | Pemicu | Dapat dinonaktifkan |
|---|---|---|---|
| Situs yang dinavigasi pengguna | Memuat dokumen | Navigasi pengguna | Tidak (kecuali tidak menavigasi) |
| Subresource situs | Memuat resource halaman | Konten halaman yang diminta pengguna | Policy tracker/mixed-content |
| DNS resolver sistem | Resolusi nama host | Request jaringan | Tidak, kecuali DoH diaktifkan |
| DNS-over-HTTPS provider pilihan | Resolusi nama host | Diaktifkan pengguna | Ya |
| Update check | Memeriksa versi baru | Hanya jika diaktifkan pengguna | Ya |

Tidak ada safe-browsing lookup, analytics, crash upload otomatis, remote configuration, atau sinkronisasi cloud pada MVP.
