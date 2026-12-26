<p align="center">
  <img src=".github/assets/hero.svg" alt="Nyx: Windows için Türkçe konuşan masaüstü asistanı" width="100%">
</p>

<p align="center">
  <img alt="Windows 11" src="https://img.shields.io/badge/Windows-11-1c8cff">
  <img alt="Rust 2024" src="https://img.shields.io/badge/Rust-2024-f74c00">
  <img alt="Arayüz: Slint" src="https://img.shields.io/badge/aray%C3%BCz-Slint-8b5cf6">
  <img alt="Erken sürüm 0.2.0" src="https://img.shields.io/badge/s%C3%BCr%C3%BCm-0.2.0%20(erken)-ffb454">
</p>

Nyx, Windows bilgisayarında yaşayan, **Türkçe** komut alan bir masaüstü asistanıdır. "Nyx" dediğinde ya da `Win+Alt+N`'yi basılı tuttuğunda dinler; ışık şeridini, müziği, sesi, uygulamaları ve ekranı yönetir. Ekranın üstündeki ada ve masaüstündeki maskot ne yaptığını gösterir. Konuşma tanıma, komut eşleştirme ve sohbet modeli bilgisayarında çalışır.

> **English:** Nyx is an open-source, local-first **Turkish voice assistant for Windows**, written in Rust with a Slint UI. It has an offline wake word (Vosk), on-device speech-to-text (whisper.cpp), a local LLM (llama.cpp), optional cloud help, a notch-style "island" overlay, a desktop mascot, BLE LED strip control (ELK-BLEDOM / Lotus Lantern) with audio, game and screen reactive effects, and a local vision agent that clicks and types for you.

## Neler yapar

| | |
|---|---|
| 🎙️ **Ses** | "Nyx" uyandırma sözü, bas-konuş, cihaz üstünde yazıya döküm, yerel nöral Türkçe sesler |
| 💬 **Sohbet ve hafıza** | Yerel modelle konuşma; hatırlamasını istediklerin bilgisayarındaki tek bir SQLite dosyasında durur ve silinebilir |
| 💡 **Işık** | BLE LED şerit: renkler, sahneler, efektler, zamanlayıcı, müziğe, ekrana ve oyuna tepki, ışığa duyarlılık için flaş sınırlayıcı |
| 🏝️ **Ada** | Çalan şarkı ve sözleri, uygulama başına ses, indirme ve kopyalama durumu, mikrofon/kamera noktaları, dosya bırakma |
| 🌙 **Maskot** | Masaüstünde dolaşan, dinlerken, düşünürken ve konuşurken değişen piksel karakter |
| 🖥️ **Ekran** | "Ekranda …" dediğinde yerel görüntü modeli tıklar ve yazar (Nyxfall); "numaraları göster", "4'e tıkla" |
| 📅 **Günlük işler** | Hatırlatıcılar, yapılacaklar, hesap ve döviz, hava durumu, pano geçmişi, ekrandaki yazıyı okuma |
| 🎮 **Oyun ve medya** | Oyun farkındalığı (bellek okuma ve enjeksiyon yok), Spotify, YouTube, medya tuşları |
| 🤝 **Kodlama ajanları** | Claude Code'un izin isteklerini ve sorularını adadan yanıtlama |
| 🧰 **Genişletme** | Kendi araçların için MCP sunucuları |

## Örnek komutlar

```text
ışıkları aç
ışığı mavi yap
ambilight aç
sesi yüzde 40 yap
spotify'da <şarkı> çal
<uygulama> uygulamasını aç
ekran parlaklığını azalt
20 saniye sonra ışığı kapat
Discord kapanınca ışığı kıs
saat kaç
```

Sabit komutların tamamı: [`phrases.tr.json`](crates/intent/data/phrases.tr.json). Kelime değiştirip aynı şeyi söylemek de çoğunlukla çalışır; emin olunmayan cümle eyleme dönüşmez.

## Bir komutun yolu

<p align="center">
  <img src=".github/assets/akis.svg" alt="Uyandırma, yazıya döküm, kurallar, yerel model, isteğe bağlı bulut, eylem" width="100%">
</p>

Önce kurallar denenir; anlaşılmayan cümle yerel modele, o da yetmezse (açtıysan) bulut yardımına gider. Modelin çıktısı güvenilmez sayılır: yalnız izin verilen komutlar çalışır.

## Güvenlik ve gizlilik

- Geri alınması zor işler adadaki **onay kartından** geçer; varsayılan düğme "İptal"dir, ses yalnız iptal edebilir.
- Yönetim modu (**Kübra**) serbest komut çalıştırmaz: küçük, sabit bir eylem listesi, güvenlik kodu ve denetim kaydı.
- Komut günlüğü isteğe bağlıdır, silinebilir ve ses içermez.
- Ses ya da yüz tanıma kimin zararsız komut verebileceğini belirler; hiçbir şeyi onaylayamaz.
- İnternet gerektiren özellikler dışarıya istek atar: model indirme, hava durumu (Open-Meteo), şarkı sözü (LRCLIB), şarkı tanıma (yalnız ses imzası), döviz kuru (TCMB), eklediğin takvim bağlantısı, Spotify ve açtıysan bulut yardımı.

## Kurulum

Gerekenler:

- Windows 11
- [Rust](https://rustup.rs) (2024 edition) ve bir C derleyicisi (`x86_64-pc-windows-gnu` + GCC ile deneniyor)
- Önerilen: NVIDIA ekran kartı (model sunucuları CUDA 12 yapılarıdır)
- İsteğe bağlı: Lotus Lantern / ELK-BLEDOM ailesinden bir BLE LED şerit

```powershell
git clone https://github.com/Gear2Head/nyx.git
```

```powershell
cargo build --release --manifest-path nyx/Cargo.toml
```

```powershell
.\nyx\target\release\nyx.exe
```

Sesli komut için **Ayarlar → Modelleri indir**. Modeller `%LOCALAPPDATA%\GearTech\Nyx\models` altına iner ve birkaç GB yer tutar. Ekran ajanının modeli ayrıca `nyxfall.exe --download` ile iner.

### Kısayollar

| Kısayol | İş |
|---|---|
| `Win+Alt+N` | Basılı tutup konuş |
| `Win+Alt+Boşluk` | Komutu yaz |
| `Win+Alt+I` | Ada |
| `Win+Alt+X` | Eylem çarkı |
| `Win+Alt+V` | Pano geçmişi |
| `Win+Alt+O` | Ekrandan yazı kopyala |

## Geliştirme

```powershell
cargo test --workspace
```

```powershell
cargo test-hub
```

`cargo test-hub` arayüz testlerini sahte bir ışıkla çalıştırır. Kod [`crates/`](crates) altında küçük parçalara ayrılmıştır:

| Parça | Görev |
|---|---|
| `hub` | Uygulamanın kendisi: pencere, ada, ses akışı |
| `voice`, `tts`, `talk` | Dinleme, konuşma, sohbet |
| `intent` | Türkçe komut eşleştirici ([ayrıntı](crates/intent/README.md)) |
| `core`, `light`, `audio`, `game`, `flash` | Işık ve tepkileri |
| `nyxfall` | Ekran ajanı |
| `mate`, `activity` | Maskot ve ada mantığı |
| `memory`, `agenda`, `identity`, `kubra`, `mcp`, `bridge` | Hafıza, takvim, kimlik, yönetim modu, araçlar, kodlama ajanları |

## Durum

Erken ve hızlı değişen bir sürüm. Otomatik testler geniş, ama özelliklerin bir kısmı henüz gerçek donanımda denenmedi; güncel liste [`TODO.md`](TODO.md) dosyasında. Arayüz ve komutlar Türkçedir.
