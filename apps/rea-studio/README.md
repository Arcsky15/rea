# REA Studio

REA Studio adalah aplikasi Mac untuk membongkar aplikasi lain dan menuliskan isinya dengan cara yang mudah dibaca AI maupun orang. Yang ditulis: layar dan tombolnya, apa yang terjadi saat tombol ditekan, alur kerjanya, dan kodenya.

Aplikasi yang dibongkar hanya dibaca. REA Studio tidak pernah menjalankannya dan tidak mengirim apa pun ke internet.

## Memakai

1. Jatuhkan aplikasi ke jendela REA Studio, atau klik kanan berkasnya di Finder dan pilih Buka Dengan.
2. Pilih kedalamannya. Standar cocok untuk hampir semua keperluan.
3. Setelah selesai, buka tab Tampilan. Klik sebuah tombol untuk melihat kode yang dijalankannya.
4. Tekan Serahkan ke AI, lalu pilih Salin perintah, Salin isi ringkas, atau Buat ZIP.

Hasil disimpan di `~/REA Studio`, satu folder untuk setiap pembongkaran. Ikon tempat sampah di daftar hasil memindahkan hasil itu ke Trash. Menghapus foldernya lewat Finder juga boleh, daftarnya ikut menyesuaikan.

## Isi folder hasil

| Berkas | Isinya |
|---|---|
| `MULAI_DI_SINI.md` | Petunjuk untuk AI: berkas mana dibaca lebih dulu dan berapa besar |
| `ringkasan.md` | Identitas, teknologi, dan kemampuan aplikasi |
| `ui.md` | Setiap layar, teks, tombol, dan akibat tombol itu |
| `alur.md` | Urutan kejadian dari pemicu sampai akibatnya |
| `kode/` | Kode per kelas, dengan `INDEX.md` sebagai daftar isi |
| `sumber/` | Berkas asli dari dalam aplikasi, kalau ada |
| `celah.md` | Bagian yang tidak terbaca dan sebabnya |
| `data/` | Data yang sama dalam bentuk JSON |

Berkas yang besar dipecah, misalnya `ui-2.md`, supaya AI tidak perlu membaca semuanya sekaligus.

## Yang perlu terpasang

- Ghidra 12 dan Java 21 atau lebih baru, untuk kode mesin (Swift, Objective-C, C, C++).
- apktool, untuk aplikasi Android.

REA Studio tidak memasang keduanya sendiri. Titik di kiri bawah jendela menunjukkan apakah alatnya sudah lengkap. Aplikasi web dan Electron tidak butuh alat tambahan.

## Batasnya

- Kode mesin yang dibongkar adalah perkiraan, bukan kode sumber asli.
- Label tombol diambil dari teks terdekat di kode, jadi bisa meleset.
- Data dari server dan keadaan saat aplikasi berjalan tidak terlihat.
- Nama yang sudah dihapus atau diacak pembuatnya tidak bisa dikembalikan.

Bongkar hanya aplikasi milikmu sendiri atau yang memang boleh kamu periksa.

## Membangun dari kode

Butuh Rust dan Xcode Command Line Tools.

```bash
./buat-aplikasi.sh
```

Hasilnya `REA Studio.app` di folder ini. Mesin pembongkarnya juga bisa dipakai tanpa jendela:

```bash
cargo run --release --manifest-path core/Cargo.toml -- "/Applications/Contoh.app"
```

Tes:

```bash
cargo test --manifest-path core/Cargo.toml
```

| Folder | Isinya |
|---|---|
| `core/src/` | Mesin pembongkar dan penulis hasil |
| `core/ghidra/` | Skrip yang mengambil fungsi dari Ghidra |
| `src-tauri/` | Jembatan antara mesin dan jendela |
| `ui/` | Tampilan jendela |
