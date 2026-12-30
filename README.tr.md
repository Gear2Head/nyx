<p align="center"><img src=".github/assets/hero.svg" alt="Nyx: Windows için Türkçe sesli asistan" width="100%"></p>

<p align="center"><a href="README.md">English</a> · <b>Türkçe</b> · <a href="README.de.md">Deutsch</a></p>

Nyx, Windows için **Türkçe** sesli asistan; yazılan **İngilizce** komutları da anlar. LED şeridini, müziği, sesi, uygulamaları ve ekranı yönetir. Konuşma tanıma ve sohbet bilgisayarında çalışır. Rust ile yazıldı.

## Özellikler

- "Nyx" uyandırma sözü ya da bas-konuş, çevrimdışı yazıya döküm
- Türkçe sesli yanıt ve yerel modelle sohbet
- Müziğe, ekrana ve oyuna tepki veren BLE LED şerit (Lotus Lantern / ELK-BLEDOM)
- Çalışırken değiştirilebilen Türkçe ve İngilizce arayüz
- Ekranın üstünde müzik, şarkı sözü, ses ve indirmeler için ada
- Masaüstünde piksel maskot
- Senin yerine tıklayıp yazan ekran ajanı
- Hatırlatıcı, hesap, hava durumu, pano geçmişi, Spotify
- Toplantı notu: mikrofonu bilgisayarda yazıya döker, sonunda özetler
- Claude Code izin isteklerini adadan yanıtlama
- MCP ile kendi araçların

## Komutlar

Sesli komutlar Türkçe; içlerindeki İngilizce ad ve sözcükler de anlaşılır. Ayarlardan İngilizce seçilince yazılan komutlar İngilizce olur, örneğin `turn the lights off in ten minutes`.

| Söyle | Ne yapar |
|---|---|
| `ışıkları aç` | Işıkları açar |
| `ışığı mavi yap` | Işığı maviye çevirir |
| `sesi yüzde 40 yap` | Sesi %40 yapar |
| `ekran parlaklığını azalt` | Ekranı karartır |
| `20 saniye sonra ışığı kapat` | Işığı 20 saniye sonra kapatır |
| `saat kaç` | Saati söyler |

[Tüm sabit Türkçe komutlar](crates/intent/data/phrases.tr.json)

## Nasıl çalışır

<p align="center"><img src=".github/assets/akis.svg" alt="Sesli bir komutun yolu" width="100%"></p>

Önce sabit kurallar, sonra yerel model, açtıysan en son bulut yardımı denenir. Ayarlardaki "Önce buluta sor" yerel modelden önce buluta sorar; özel cümleler yine bilgisayarda kalır. Modeller yalnız izin verilen komutları çalıştırabilir.

## Gizlilik ve güvenlik

Riskli işler onay kartında senin tıklamanı ister. Modeller, hafıza ve komut günlüğü bilgisayarında kalır. İnternet; model indirme, hava durumu, şarkı sözü, şarkı tanıma, döviz kuru, takvim bağlantın, Spotify, isteğe bağlı bulut yardımı ve bulut modeli seçtiğinde yazılı sohbet için kullanılır.

## Kurulum

Gerekenler: Windows 11, [Rust](https://rustup.rs) ve GCC (`x86_64-pc-windows-gnu`). NVIDIA ekran kartı önerilir.

```powershell
git clone https://github.com/Gear2Head/nyx.git
```

```powershell
cargo build --release --manifest-path nyx/Cargo.toml
```

```powershell
.\nyx\target\release\nyx.exe
```

Sesli komut için **Ayarlar → Modelleri indir**. İndirme birkaç GB.

Güncelleme: bildirim alanı menüsünde “Güncelleme…”. GitHub'daki sürümleri kendiliğinden denetleme, sen açana kadar kapalıdır.

### Kurulum dosyasını derle

[Inno Setup](https://jrsoftware.org/isinfo.php) 6.3 ya da yenisi (`winget install JRSoftware.InnoSetup`) kuruluyken ve Nyx kapalıyken:

```powershell
powershell -ExecutionPolicy Bypass -File nyx\installer\build.ps1
```

`nyx\target\installer` klasörüne `Nyx-Setup-{sürüm}-x64.exe` dosyasını koyar ve SHA-256 özetini yazar. Hiçbir şey yüklemez. Kurulum yönetici izni istemez; kaldırırken "sil" demedikçe ayarların ve modellerin kalır.

Kurulum dosyası imzalı değil, bu yüzden Windows “Windows kişisel bilgisayarınızı korudu” diyebilir. Dosyayı kendin derlediysen ya da SHA-256 özeti sürüm sayfasındakiyle aynıysa **Ek bilgi**, sonra **Yine de çalıştır** de.

| Kısayol | İş |
|---|---|
| `Win+Alt+N` | Basılı tutup konuş |
| `Ctrl+Win` | Basılı tutup söyle, imlecin olduğu yere yazılsın |
| `Win+Alt+Boşluk` | Komut yaz |
| `Win+Alt+I` | Ada |
| `Win+Alt+X` | Eylem çarkı |
| `Win+Alt+V` | Pano geçmişi |
| `Win+Alt+O` | Ekrandan yazı kopyala |
| `Win+Alt+S` | Ekranın bir bölümünü ya da tıkladığın denetimi resim olarak al |

## Durum

Erken sürüm. Bazı özellikler gerçek donanımda henüz denenmedi: [TODO.md](TODO.md).

## Lisans

[MIT](LICENSE)
