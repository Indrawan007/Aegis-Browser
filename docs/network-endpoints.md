# Aegis Network Endpoints

Dokumen ini mencatat setiap koneksi jaringan yang dapat dilakukan browser di
luar koneksi yang diminta langsung oleh pengguna.

## Saat ini (Phase 4 / M4)

`aegis-network` mengimplementasikan client HTTP/1.1, HTTP/2, HTTPS, validasi TLS,
DNS sistem, dan opsi DNS-over-HTTPS (DoH) yang eksplisit. **Tidak ada endpoint
default yang dikontak saat startup/library load**; koneksi hanya terjadi ketika
pemanggil (browser/network process) menjalankan request yang sudah
diautorisasi.

| Endpoint / target | Tujuan | Pemicu | Dapat dinonaktifkan |
|---|---|---|---|
| Situs/resource yang diminta pengguna | Memuat dokumen/subresource | Navigasi/resource load yang diotorisasi | Ya, dengan tidak memuat / policy block |
| DNS resolver sistem | Resolusi nama host | Request HTTP/HTTPS saat DoH nonaktif | Tidak, kecuali DoH aktif |
| DNS-over-HTTPS endpoint yang dikonfigurasi | Resolusi nama host via HTTPS (`application/dns-message`) | Hanya jika `NetworkConfig::doh` diisi | Ya (default: nonaktif) |

## Kebijakan

- Tidak ada telemetry, analytics, crash upload otomatis, remote config, atau
  safe-browsing lookup.
- DoH bukan default; endpoint harus dipilih/diaktifkan secara eksplisit oleh
  konfigurasi produk/pengguna.
- Redirect HTTPS ke HTTP tidak diikuti otomatis; downgrade ditandai untuk
  keputusan lapisan browser/policy.
- Request tanpa `RequestAuthorization` valid ditolak.

## Rencana

| Endpoint | Tujuan | Pemicu | Dapat dinonaktifkan |
|---|---|---|---|
| Update check | Memeriksa versi baru | Hanya jika diaktifkan pengguna | Ya |
