<div align="center">

![Live Chat Monitor — Overlay chat TikTok + YouTube Live yang ringan](docs/assets/banner.svg)

# Live Chat Monitor

**Overlay chat TikTok + YouTube Live yang ringan untuk streamer game**

![Versi 4.0.0](https://img.shields.io/badge/version-4.0.0-25f4ee?style=flat-square&labelColor=131823)
![Platform Windows x64](https://img.shields.io/badge/platform-Windows%20x64-fe2c55?style=flat-square&labelColor=131823)
![Tauri v2](https://img.shields.io/badge/Tauri-v2-38bdf8?style=flat-square&labelColor=131823)
![Rust](https://img.shields.io/badge/Rust-2021-facc15?style=flat-square&labelColor=131823)

</div>

Aplikasi desktop overlay ringan (Tauri v2 + Rust + vanilla HTML/CSS/JS) bagi streamer yang ingin memantau komentar live chat TikTok dan YouTube sekaligus di atas game, OBS, atau aplikasi lain tanpa perlu membagi layar atau membuka browser berat. Seluruh tampilan transparan, selalu di atas (*always-on-top*), dapat dikunci agar tembus klik (*click-through*), dan menyimpan pengaturan secara lokal tanpa login.

> **English summary:** Live Chat Monitor is a lightweight Windows desktop overlay built with Tauri v2, Rust, and vanilla HTML/CSS/JS for streamers who want to read combined TikTok and YouTube Live chat on top of games. It features click-through lock mode, a collapsible TikTok viewer panel, a non-overlapping join strip with burst aggregation, permanent share rows, bounded auto-retry, and no telemetry or login.

---

## Galeri Tampilan

| Tampilan Utama (Mode Demo) | Panel Penonton TikTok |
| :---: | :---: |
| ![Tampilan utama Live Chat Monitor dengan panel penonton di kiri, header, dan daftar chat gabungan TikTok serta YouTube](docs/screenshots/overview.png) | ![Panel penonton TikTok tinggi penuh dengan jumlah penonton ringkas dan daftar nama yang bisa di-scroll](docs/screenshots/viewer-panel.png) |
| *Tampilan overlay gabungan TikTok + YouTube dengan panel penonton di kiri (tangkapan sebelum strip join v4).* | *Panel penonton TikTok tinggi penuh dengan header sticky dan daftar hingga 50 nama yang dapat di-scroll.* |

| Strip Join Tetap (v4) | Mode Kunci (Click-through) |
| :---: | :---: |
| ![Strip join tetap satu baris di bawah header menampilkan pengguna yang bergabung tanpa menutupi chat](docs/screenshots/join-strip.png) | ![Mode Kunci aktif dengan indikator kecil Terkunci Ctrl+Shift+L, header disembunyikan, dan panel tetap tampil](docs/screenshots/locked-mode.png) |
| *Strip join non-overlay tepat di bawah header dengan dukungan ringkasan burst dan fade-out otomatis.* | *Mode Kunci (`Ctrl+Shift+L`): header & pegangan resize hilang, mouse menembus ke game di bawahnya.* |

| Pengaturan Overlay | Wrapping Komentar Gabungan |
| :---: | :---: |
| ![Panel Pengaturan berisi slider ukuran font komentar, ukuran font penonton, dan toggle tampilan](docs/screenshots/settings.png) | ![Contoh gelembung chat panjang YouTube dan TikTok yang terbungkus rapi dalam overlay](docs/screenshots/youtube-emoji.png) |
| *Slider ukuran font komentar & penonton serta toggle gift/Super Chat, join, share, dan panel penonton.* | *Tampilan wrapping komentar panjang dari YouTube dan TikTok dalam mode gelap transparan.* |

> [!NOTE]
> Seluruh tangkapan layar di atas diambil menggunakan **mode demo (`--demo`)** berisi data dummy, bukan akun atau penonton sungguhan.

---

## Fitur Utama

| Ikon | Fitur | Deskripsi |
| :---: | :--- | :--- |
| ![Ikon ringan](docs/assets/icon-lightweight.svg) | **Ringan & Minimalis** | Binary native kecil tanpa framework frontend berat; backend idle hampir tanpa beban CPU. |
| ![Ikon tembus klik](docs/assets/icon-clickthrough.svg) | **Tembus Klik (Mode Kunci)** | Header & pegangan resize kuning `⅃` disembunyikan sehingga mouse menembus langsung ke game/OBS. |
| ![Ikon gabungan platform](docs/assets/icon-platforms.svg) | **Gabungan Platform** | Pantau TikTok Live saja, YouTube Live saja, atau keduanya sekaligus dalam satu kolom chat rapi. |
| ![Ikon panel penonton](docs/assets/icon-viewers.svg) | **Panel Penonton TikTok** | Panel tinggi penuh di sisi kiri (maks 50 nama, sticky header, `SetWindowPos` atomik tanpa merusak posisi chat). |
| ![Ikon join strip](docs/assets/icon-join-strip.svg) | **Strip Join & Share** | Join tampil sebagai satu baris tetap dengan ringkasan burst (`+N lainnya joined live`); share tampil permanen di chat. |
| ![Ikon emoji](docs/assets/icon-emoji.svg) | **Emoji & Wrapping Rapi** | Mendukung emoji Unicode serta emoji kustom gambar YouTube dengan fallback teks bila gagal dimuat. |
| ![Ikon reconnect](docs/assets/icon-reconnect.svg) | **Auto-Retry Terbatas** | Error sementara koneksi awal TikTok (`ttwid` kosong pada HTTP 200, timeout, jaringan) di-retry maks 3× (`5, 15, 45 dtk`). |
| ![Ikon hotkey](docs/assets/icon-hotkey.svg) | **Global Hotkey & Tray** | Kendalikan kunci overlay dan ukuran font komentar dari dalam game tanpa `Alt+Tab`, plus akses penuh dari System Tray. |

---

## Angka Ringan (Build Release v4.0.0)

| Artefak | Ukuran |
| :--- | :--- |
| Installer NSIS (`Live Chat Monitor_4.0.0_x64-setup.exe`) | **~1,5 MB** (1,45 MiB / 1.517.151 byte) |
| Installer MSI (`Live Chat Monitor_4.0.0_x64_en-US.msi`) | **~2,0 MB** (2,01 MiB / 2.109.440 byte) |
| Executable (`live-chat-monitor.exe`) | **~3,9 MB / sekitar 4 MB** (3,89 MiB / 4.079.104 byte) |
| Profil build | `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true` |
| Penggunaan RAM | Rendah — memakai runtime WebView2 bawaan Windows tanpa bundel Chromium terpisah |

---

## Instalasi (Windows 10/11 x64)

1. Unduh file installer terbaru dari halaman **Releases** repository ini (disarankan versi NSIS `*-setup.exe`, atau gunakan `*.msi`).
2. Pastikan **Microsoft Edge WebView2 Runtime** sudah terpasang (biasanya sudah tersedia di Windows 10/11 terbaru).
3. Jalankan installer lalu buka **Live Chat Monitor**.

> [!WARNING]
> **Peringatan Windows SmartScreen & Antivirus:** Installer saat ini **belum ditandatangani secara digital (*unsigned*)**. Karena itu, Windows SmartScreen dapat menampilkan *"Windows protected your PC"* atau beberapa antivirus memunculkan *false positive* heuristik — ini hal yang umum untuk binary Rust/Tauri independen yang belum memiliki sertifikat code-signing. Jika yakin mengunduh dari halaman Releases resmi repository ini, klik **More info → Run anyway** (atau cocokkan hash SHA-256 yang tercantum di catatan rilis).

---

## Cara Pakai

### Menghubungkan Platform
Klik badge status **TikTok** atau **YouTube** di header (atau klik ikon **Live Chat Monitor** di System Tray → **Pengaturan**):
- **TikTok:** masukkan username tanpa `@`, lalu klik **Connect**.
- **YouTube:** masukkan `@handle` (atau handle tanpa `@`), URL channel (`youtube.com/@handle`, `/channel/...`, `/c/...`), link live/video (`watch?v=...`, `youtu.be/...`, `/live/...`), atau video ID 11 karakter, lalu klik **Connect**.

> [!TIP]
> Bila koneksi TikTok sempat gagal mendapatkan cookie `ttwid` atau timeout, biarkan aplikasi mencoba ulang otomatis hingga `Mencoba ulang (3/3)`. Klik **Disconnect** untuk membatalkan retry kapan saja.

### Kontrol & Hotkey

| Aksi | Cara / Shortcut |
| :--- | :--- |
| Geser posisi window | Tarik ikon `⋮⋮` atau judul `Chat` di header |
| Ubah ukuran window | Tarik tepi window atau pegangan siku kuning `⅃` di pojok kanan bawah (`minHeight: 200 px`) |
| Atur transparansi latar | Geser slider `30%–100%` di header (header, strip join, chat, panel penonton) |
| Kunci / Buka Kunci (click-through) | Tombol **Kunci** atau **`Ctrl+Shift+L`** (juga tersedia di System Tray) |
| Perbesar font komentar (`10–28 px`) | **`Ctrl+Shift+=`** / **`Ctrl+Shift+Numpad+`** atau slider di Pengaturan |
| Perkecil font komentar (`10–28 px`) | **`Ctrl+Shift+-`** / **`Ctrl+Shift+Numpad-`** atau slider di Pengaturan |
| Ukuran font penonton (`9–20 px`) | Slider **Ukuran Font Penonton** di Pengaturan (default `11 px`) |
| Keluar / Buka Pengaturan saat terkunci | Klik ikon aplikasi di **System Tray** |

Pengaturan dan log lokal disimpan di `%APPDATA%\com.comantmonitor.livechat\`:
- `config.json` — username, input YouTube, opacity, ukuran font, posisi/ukuran dasar window, status kunci, dan seluruh toggle.
- `connection.log` — diagnostik koneksi bebas data pribadi (rotasi otomatis ~200 KB ke `connection.log.1`); tombol **Buka folder log** tersedia di panel **Tampilkan log**.

> [!NOTE]
> **Sumber data panel penonton TikTok:** Karena TikTok tidak menyediakan daftar seluruh penonton online tanpa login/cookie sesi, panel memprioritaskan `top_viewers()` dari `RoomUserSeq` lalu melengkapinya dengan penonton aktif terbaru (`Chat`/`Gift`/`Join`/`Like`/`Social`) hingga maksimal 50 nama dengan label sumber yang jujur (`Top penonton`, `Top & aktif`, atau `Aktif terbaru`).

---

## Build dari Source

### Prasyarat (Windows)
1. **Visual Studio Build Tools 2022** dengan workload **Desktop development with C++** (MSVC + Windows SDK).
2. **Rust (`stable-msvc`)**: https://rustup.rs/
3. **Tauri CLI v2**:
   ```powershell
   cargo install tauri-cli --version "^2" --locked
   ```
4. **Microsoft Edge WebView2 Runtime** (Evergreen Standalone Installer x64).

*Catatan pengguna Windows AtlasOS:* bila installer Build Tools gagal karena layanan sistem dinonaktifkan, nyalakan `msiserver` dan `wuauserv` sementara sebagai `Manual` lewat PowerShell Administrator.

### Perintah Build

```powershell
cargo check
cargo test
cargo tauri build
```

Hasil build berada di:
- `target\release\live-chat-monitor.exe`
- `target\release\bundle\nsis\Live Chat Monitor_4.0.0_x64-setup.exe`
- `target\release\bundle\msi\Live Chat Monitor_4.0.0_x64_en-US.msi`

> [!NOTE]
> Folder `target/` menyimpan cache kompilasi Rust dan dapat berukuran **beberapa gigabyte** (sudah masuk `.gitignore`). Build release pertama juga memerlukan waktu beberapa menit karena kompilasi awal + `lto = true`.

---

## Mode Demo & Selftest

- **Mode demo (tanpa jaringan):** menampilkan pesan dummy TikTok + YouTube, contoh share permanen, panel penonton dummy, serta simulasi join tunggal dan burst 8 join.
  ```powershell
  cargo tauri dev -- -- --demo
  ```
- **Mode selftest headless (tanpa UI / tanpa jendela):** menjalankan `TikTokProvider` satu kali (mengikuti retry bawaan `5/15/45` detik) selama 60 detik pasca-connect (atau timeout total 120 detik), menulis statistik bebas data pribadi ke `%APPDATA%\com.comantmonitor.livechat\selftest.log`, lalu keluar dengan exit code `0` (`LULUS`) atau `1` (`GAGAL`).
  ```powershell
  target\release\live-chat-monitor.exe --selftest <username>
  ```

---

## Struktur Proyek

```text
.
├── Cargo.toml                  # Workspace & profil release ringkas (opt-level "z", lto)
├── docs/
│   ├── assets/                 # Banner & ikon fitur SVG ringan
│   └── screenshots/            # Tangkapan layar mode demo
├── src-tauri/
│   ├── tauri.conf.json         # Konfigurasi window, bundle, versi 4.0.0
│   ├── capabilities/           # Permission Tauri v2 minimal (default-deny)
│   └── src/
│       ├── main.rs             # Entry point binary
│       ├── lib.rs              # Setup tray, hotkey, command IPC, early-exit --selftest
│       ├── config.rs           # Load/save atomik config.json & validasi batas monitor
│       ├── state.rs            # State aplikasi & ekspansi panel atomik (SetWindowPos)
│       ├── diag_log.rs         # Tracing diagnostik & rotasi connection.log bebas PII
│       ├── selftest.rs         # Runner headless --selftest & penulis selftest.log
│       └── providers/
│           ├── mod.rs          # Trait ChatProvider, model pesan, dedup, format angka
│           ├── tiktok.rs       # Provider TikTok (piratetok-live-rs) + retry terbatas
│           └── youtube.rs      # Provider YouTube (Innertube live chat)
└── ui/
    ├── index.html              # Layout overlay, panel penonton, strip join, Pengaturan
    ├── styles.css              # Tema gelap transparan, scrollbar tipis, pegangan kuning
    ├── join-strip.js           # State machine murni strip join & agregasi burst
    └── main.js                 # Sinkronisasi Tauri IPC, render chat aman (textContent)
```

### Menambah Provider Baru
1. Buat modul baru di `src-tauri/src/providers/` (mis. `twitch.rs`) dan implementasikan trait `ChatProvider` dari `src-tauri/src/providers/mod.rs`:
   ```rust
   impl ChatProvider for NewProvider {
       async fn run(&self, tx: mpsc::Sender<ChatMessage>) -> Result<(), String> {
           // Kirim ChatMessage ke tx; batching & dedup ditangani dispatcher utama
           Ok(())
       }
   }
   ```
2. Tambahkan varian di `enum Platform` (`providers/mod.rs`), ikon SVG di `ui/main.js`, serta command/field input di `lib.rs` dan `ui/`.

---

## Changelog Ringkas v4.0.0

- **Strip join dengan penghitung burst:** menggantikan toast melayang dengan satu baris tetap non-overlay (`1.8em`) di bawah header, ringkasan burst (`NamaUser +N lainnya joined live`), batas antrian 50, dan fade-out otomatis tanpa layout shift.
- **Notifikasi share permanen:** event share TikTok (`WebcastSocialMessage` aksi share) tampil sebagai baris kecil permanen dengan filter nama asli dan dedup 30 detik.
- **Panel penonton TikTok tinggi penuh:** header sticky berlogo TikTok + jumlah penonton ringkas, daftar maks 50 nama yang bisa di-scroll (posisi scroll dipertahankan), slider ukuran font penonton (`9–20 px`), serta ekspansi window atomik (`SetWindowPos`).
- **Retry koneksi TikTok terbatas:** error sementara tahap awal (`ttwid` kosong pada HTTP 200, timeout, gangguan jaringan) di-retry otomatis maks 3× (`5, 15, 45` detik) dengan pencegahan double-click Connect.
- **Diagnostik `connection.log` & `--selftest`:** pencatatan error teknis bebas data pribadi (rotasi ~200 KB + tombol **Buka folder log**) dan mode pengujian headless tanpa jendela.
- **Pegangan resize kuning tetap:** opsi warna latar & preset warna pegangan dihapus agar tampilan dan pengaturan lebih ringkas (config lama tetap kompatibel).

---

## Disclaimer

- **Bukan Proyek Resmi:** Live Chat Monitor adalah proyek independen yang **tidak resmi** dan **tidak berafiliasi, disponsori, atau didukung** oleh TikTok maupun YouTube.
- **Jalur Tidak Resmi:** Koneksi TikTok (`piratetok-live-rs`) dan YouTube (endpoint internal Web Innertube) tidak menggunakan API resmi sehingga dapat berhenti bekerja sewaktu-waktu apabila platform mengubah protokolnya.
- **Risiko Pembatasan IP:** Menghubungkan ulang terlalu sering dalam waktu singkat dapat memicu pembatasan sementara oleh server TikTok atau YouTube (`HTTP 403/429`).
- **Merek Dagang:** Seluruh nama, merek, dan logo (termasuk TikTok dan YouTube) adalah milik masing-masing pemiliknya.
- **Privasi:** Aplikasi ini berjalan **tanpa telemetry** dan **tanpa login**. Pengaturan dan log diagnostik (`connection.log`, `selftest.log`) disimpan lokal di komputer Anda dan tidak dikirim ke pihak mana pun selain koneksi langsung ke platform live yang Anda pilih.
