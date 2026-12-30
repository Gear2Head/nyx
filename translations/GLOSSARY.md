# Words of the interface

The texts in the `.slint` files are Turkish and are the source. `en/LC_MESSAGES/<crate>.po` holds their English, one file for each crate with windows, and is built into the program.

## Adding a text

1. Write it in the `.slint` file as `@tr("Türkçe metin")`. Values go in as `@tr("{} sesini aç", name)`, a whole sentence at a time. A count is `@tr("{n} site" | "{n} site" % count)`.
2. When one Turkish text needs two English ones, give it a context: `@tr("power" => "Kapat")`.
3. Add its English to the `.po` file. `cargo test -p nyx-light translations` names what is missing.

"%" goes before the number in Turkish and after it in English, so a percentage is `@tr("%{}", value)`.

## Terms

| Turkish | English | Note |
|---|---|---|
| Ada, Dinamik ada | Island | |
| Ajan | Agent | Coding agents, and Valorant's |
| Animasyon | Animation | |
| Asistan | Assistant | |
| Bellek | RAM | On the system view. The kept notes are "Memory" |
| Bulut yardımı | Cloud help | |
| Çalma listesi | Playlist | |
| Can göstergesi | Health display | |
| Defter, İstek defteri | Request log | |
| Denetim günlüğü | Audit log | |
| İşlemci | CPU | |
| Ekran kartı | GPU | "Graphics card" inside a sentence. |
| Görünüm | Look | Klasik, Gelişmiş, Oda, Gün, Konsol, Sohbet: Classic, Advanced, Room, Day, Console, Chat |
| Hafıza | Memory | What Nyx remembers |
| Hub | Hub | |
| İğnele | Pin | |
| Işık | Light | |
| Karşılama | Welcome | |
| Kendini kontrol | Self-check | |
| Komut kaydı | Command log | |
| Kota | Quota | |
| Kumanda | Controller | The strip's own controller |
| Maskot | Mascot | The mate on the desktop is the mascot too |
| Misafir modu | Guest mode | |
| Mod | Mode | |
| Mola hatırlatıcısı | Break reminder | |
| Müzik ritmi | Music rhythm | |
| Nyx kız, Hilal | Nyx Girl, Crescent | The two mascots |
| Onay, Onayla | Approval, Approve | |
| Oyun tepkileri | Game reactions | |
| Pano | Clipboard | |
| Raf | Shelf | |
| Rutin | Routine | |
| Sahne | Scene | |
| Ses düzeyi | Volume | |
| Ses hatası | Mishearing | |
| Sesli komut, Sesli yanıt | Voice command, Spoken reply | |
| Şerit, Şerit ayarı | Strip, Strip tuning | |
| Uyarılar | Alerts | |
| Vazgeç, İptal | Cancel | |
| Yankı giderme | Echo cancellation | |
| Zamanlama | Schedule | |

Names stay as they are: Nyx, Kübra, Lantern, Lutheus Manage, Spotify, Claude, agy, Ludusavi, Shazam. Nyx is "she".

American spelling, sentence case for titles and buttons, no full stop on buttons. A button says what it does: "Turn off the light", not "Close".
