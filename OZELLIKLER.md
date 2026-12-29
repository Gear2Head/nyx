# Nyx özellik havuzu (2026-12-25)

Fikir listesidir, plan ya da söz değildir. Boyut: K küçük, O orta, B büyük. ★ = önerilen.
Kaynak: gece raporu (issue 2) ve 60 kadar deponun README taraması. Kod okunmadı; uzun README'lerin yalnız başı okundu.
"Nyx'te var mı" kontrolü her madde için yapılmadı.

## Kararlaştırılanlar
- Sohbetli welcome ekranı (`agy` + yerel model, onay kartı).
- Ses kimliği, misafir modu, yabancıya fotoğraf ve video (30 sn, şifreli, yerel, 7 gün), yüz tanıma.
- Lychnos entegrasyonu: okuma, ek okuma araçları, onaylı eylemler, canlı uyarılar.
- Adada kelime kelime şarkı sözü, çoklu etkinlik, oyuna duyarlı eylem çarkı.
- Model RAM/VRAM izleme ve boşaltma, LocalSend uyumlu dosya gönderme.
- İstenmeyen: telefondan kumanda, telefona bildirim.

## Gece raporundan (henüz karar verilmedi)
- ★ "Geri al" ve "hayır, mavi yap" (O)
- ★ Yüklü her oyun ve programı adıyla açma (O)
- ★ Konuşurken söz kesme: sızıntı testi, kulaklık, hoparlör (B)
- ★ "Nyx" demeden devam (O); cümle sonunu anlama, "bir saniye" (O)
- "Olunca yap" (O); seçili metni çevir/özetle (O); fotoğraftaki yazı ve resim sorusu (O)
- Konuşarak rutin öğretme (O); dinlerken müziği kısma, uygulama sesi (O)
- Küçükler: kulaklığa ses verme, ekran görüntüsü, "neden yapmadın", "tekrar et", fare tuşuyla konuşma, "30 dakika dinleme", gece kısık ses, kulaklık şarjı, resim dönüştürme, QR ile bağlantı aktarma, sesle tema
- Önce düzeltilecek hatalar: hafıza konu çakışması, koşullu cümlenin hemen çalışması, konuşan yüzün açılmaması, özel notların buluta gitmesi, çökme kaydı, ses süzgeci

## Yeni: ses ve konuşma
- ★ Yankı giderme, gürültü bastırma, otomatik ses seviyesi (O) sonora
- ★ Türkçe sayı, tarih, para, kısaltmayı doğru okuma (K) ahenk
- ★ Cihaz ve oda adlarına özel kısıtlı komut tanıma (O) speech-to-phrase
- ★ Yanlış uyanmaya ikinci aşama doğrulayıcı (O); sentetik sesle özel uyandırma sözü eğitme (O) openWakeWord
- ★ Konuşma sırasında ayrı "dur" sözü (K) linux-voice-assistant
- Duygulu ve gülen Türkçe ses (O) ahenk
- Belgeyi sesli okuma, ses dosyası yapma (O) ahenk
- Ses/video/bağlantıyı yazıya dökme ve özetleme, altyazı dışa aktarma (O) vibe
- Yabancı konuşmayı satır satır çevirme (B) kotone
- Her kutuya temizlenmiş dikte, dolgu sözcükleri ayıklama (O) PROJECT-OASIS, isair/jarvis
- Cevabın nereye kadar duyulduğunu izleme (O); mikrofon kopunca oturumu sürdürme (O) sidevoice-voice
- Ortam konuşmasını kısa süre tutup adı geçince bağlam yapma (O, gizlilik) isair/jarvis
- Yapay zekâ ses değiştirici ve sanal mikrofon (B) kotone

## Yeni: hafıza ve akıl
- ★ Eski bilgiyi silmeden geçersiz kılma, her bilginin kaynağını tutma (B) graphiti
- ★ Hafızayı görüp düzenleme ve sabitleme ekranı (O) letta, isair/jarvis
- ★ Hassas veriyi kayda ve modele gitmeden maskeleme (K) isair/jarvis
- ★ Gün sonunda konuşmalardan ders çıkarma (O) cognee, EverOS
- Hafızayı düzenlenebilir Markdown dosyalarında tutma (O) EverOS
- Anahtar kelime + anlam + ilişki birlikte arama (O) graphiti
- "Geçen salı ne söz verdim?" tarihli hatırlama (O) Jikimao
- Modele hiç gitmeyen özel günlük (K) Jikimao
- Belge, görsel, ses hafızaya alma (B) EverOS
- Tekrarlanan işi fark edip rutin önerme (B) screenpipe
- Karmaşık işi adımlara bölüp paralel yürütme (B) UFO
- ★ Yalnız ilgili MCP araçlarını modele verme (O) isair/jarvis
- `SKILL.md` beceri paketleri (O) openinterpreter, isair/jarvis
- Hızlı model konuşurken güçlü modelin arka planda çalışması (B) pipecat
- Kodlama ajanlarına sesle görev verme (O) TerpPilot
- Zamanlanmış yerel görevler (O) screenpipe
- Araç ve düşünme adımlarını canlı izleme (O) UI-TARS
- Wikipedia yedeği, yerel arama motoru (O) isair/jarvis, agenticSeek

## Yeni: ekran otomasyonu
- ★ "Numaraları göster", "4'e tıkla" (O) TerpPilot
- ★ Riskli eylemde modelden bağımsız onay kapısı ve tek acil durdurma (K) TerpPilot, kotone
- ★ Fareyi ve odağı çalmadan arka planda uygulama kontrolü (B) cua, TerpPilot
- Sesli fare ızgarası (O) talon
- Ekrana ok ve daire çizip gösterme (B) TerpPilot
- Tek model çağrısında birkaç adım (O) UFO
- Tarayıcıyı sayfa yapısıyla kontrol (O) browser-use, UI-TARS
- İzole ortamda kod çalıştırma (B) cua, openinterpreter
- Gösterilen işi öğrenme (B) ShowUI
- Uygulama gruplarını ekranlara yerleştirme (K) PROJECT-OASIS
- Pencere düzeni, üstte tutma, renk seçici, ekran cetveli (O) PowerToys
- Dosyayı kim kilitliyor (K) PowerToys, Lychnos tarafında

## Yeni: ada ve arayüz
- ★ Mikrofon, kamera kullanım noktaları (K) dynamic-island, WinOrbit
- ★ Ses, parlaklık, Caps Lock, klavye dili bildirimleri (K) dynamic-island
- ★ Kopyalama ve indirme ilerleme halkası (O) dynamic-island
- ★ Kodlama ajanı onay beklerken ada turuncu, adadan izin ver/reddet (K) WinOrbit
- ★ Tam ekranda otomatik gizlenme, boşta düşük CPU (K) pillar
- Dosya rafı: sürükle, sıkıştır, dönüştür (O) dynamic-island
- Kontrol merkezi: Wi-Fi, Bluetooth, gece ışığı, uyanık tut (O) WinOrbit
- Windows bildirimlerini adada toplama (O, paket kimliği ister) pillar
- Boyutlandırma, fırlatıp gizleme, imlecin monitörünü izleme (O) dynamic-island
- Masaüstü widget'ları, kenardan açılan panel (B) glance
- Klavyeyle gezinme, ekran okuyucu desteği (K) pillar
- Komut çubuğu ve dosya önizleme (B) Flow.Launcher
- Aç/Kaydet penceresinde klasöre atlama (K) Flow.Launcher

## Yeni: maskot
- ★ Müzikte dans, yazarken eşlik, boşta uyuma, duygu tepkileri (O) dynamic-island
- ★ Tutup fırlatma, pencere üstünde yürüme, çoklu monitör (O) desktopPet
- ★ Kodlama ajanının durumuna tepki (O) openpets
- ★ Tam ekranda tıklamayı arkaya geçirme (K) Jikimao
- Birden çok karakter: ayrı ses, kişilik, hafıza, kostüm (B) Jikimao, jarvis
- Açlık, ilgi, enerji oyunu (O) openpets
- Birlikte izleme ve sohbet (B, gizlilik) Jikimao
- Kostüm editörü (O) desktopPet

## Yeni: ışık
- ★ Sıcaklık, fan, ekran rengine göre ışık (O) OpenRGB
- ★ Oyun ve uygulama olaylarına ışık profilleri (O) Artemis
- OpenRGB ile diğer marka cihazlar (B) OpenRGB
- Anahtar kareli efekt ve cihaz yerleşim editörü (B) Artemis
- Efekt zamanlayıcı, yerel tetikleme (K) OpenRGB

## Yeni: oyun
- ★ Oyun öncesi kontrol: ekran Hz, Bluetooth ses kalitesi, fare ivmesi (O) kotone
- ★ Sesle OBS sahnesi ve son anı kaydetme (O) kotone
- FPS ve sıcaklık katmanı (B) kotone
- Tek oyunculu kayıtlarını yedekleme (O) kotone
- CS2/LoL oyun verisiyle geri sayım (B) kotone
- Oyun sohbetine güvenli dikte (O) kotone
- Nabız bandı tepkisi (O) kotone
- Oyun koluyla kısayol, oyuna göre güç ayarı (O) HandheldCompanion

## Yeni: sistem, sağlık, ev
- ★ Açılışta sesli brifing (K) jarvis
- ★ Kablosuz cihaz pil uyarısı (O) glance
- ★ PC bekçisi: imzasız program, madenci, donan süreç (O) jarvis, Lychnos ile
- ★ Mola hatırlatıcı (K) stretchly; Pomodoro ve istatistik (O) pomotroid
- "İzlediğim bitince kapat" (K) jarvis
- winget güncelleme, İndirilenler düzenleme, haftalık yedek (O) jarvis
- Disk haritası, eski büyük dosyalar (O) glance
- Yapay zekâ kotası ve bakiye takibi (O) glance
- İkinci PC ile eşleşme (B) glance
- Akıllı ev (B) home-assistant
- Duvar kağıdına ses ve hava tepkisi (B) lively

## Yeni: güvenlik ve geliştirme
- ★ Her özelliğin nereye veri gönderdiğini gösteren gizlilik paneli (K) jarvis
- ★ "Doktor" komutu: kendi kendine sağlık kontrolü (K) TerpPilot
- ★ Ses cihazsız tekrar oynatılabilir testler (O) ovoscope
- ★ API anahtarlarını Windows Kimlik Yöneticisi'nde tutma (K) AiGameCompanion
- Eklenti mağazası ve izinli eklenti (B) kotone, openpets
- Düşük güç modu (K) isair/jarvis
- Fiziksel tuş pedi (O) PROJECT-OASIS

## Önermediklerim
- Oyuna sesle tuş basma: hile koruması hesabı riske atabilir.
- CAPTCHA ve bot tespitini aşmaya yönelik adımlar.
- Açık oturumları başka ortama taşıma: çalınma riski yüksek.
- Windows temizleme/debloat: geri dönüşü zor.

## Lisans
Yalnız fikir alınır, kod kopyalanmaz: GPL (Selection, agenticSeek, WinOrbit, lively, OpenRGB) ve belirsiz ya da ticari olmayan lisanslı (screenpipe, isair/jarvis, komar-hubs/jarvis, Artemis, mumble, HandheldCompanion, Jikimao).
