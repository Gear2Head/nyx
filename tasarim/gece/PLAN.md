# Beş yönün planı

Bu dosya örneklerin neden böyle olduğunu ve sorulmadan verilen kararları tutar. Örneklerin hepsi `index.html` içinden açılır.

## Ortak kurallar

- Yazı Geist; Geist Mono yalnız ölçü, saat, yol ve kodda. Nötrler `theme.slint` ile aynı.
- Renk yalnız ışığın ya da kapağın gerçekten gösterdiği renktir. Sarı ve kırmızı yalnız gerçek sorunda.
- Her örnekte bir tek gösterişli an vardır, gerisi sakindir. Hareketler yarıda kesilebilir yaylardır, hızlarını korur.
- `ortak.js` davranışı tutar (ışık, medya, Nyx, Kübra onayı, ayarlar, gün). Görünüşü her örnek kendi dosyasında çizer.
- Ada beş örnekte de aynı durumlardan geçer: kapalı, müzik, parça değişti, düzey, ses, onay. Her örnek bunu kendi diliyle çizer.

## Beş yön

| | 1 Gelişmiş | 2 Oda | 3 Gün | 4 Konsol | 5 Sohbet |
|---|---|---|---|---|---|
| Yapı | Menü, yedi sayfa, üstte şerit | Tek çizim, sayfa yok | Tek zaman ekseni | Tek yüzey, kanallar | Tek akan metin |
| Gezinme | Menü ve sekmeler | Kamera nesneye yaklaşır | Zamanda kaydırma | Tuşlar, gezinme yok | Yazmak, konuşmak |
| Yoğunluk | Orta | Çok az | Az, eksende yoğun | En yüksek | Az |
| Yazı | 40 px başlık, 14 px gövde | Nesnenin yanında kısa adlar | Dev saat | 11 ile 13 px etiketler | 32 px cümleler |
| Denetimler | Alışılmış denetimler, büyük alanlar | Nesnenin kendisi | Şimdi çizgisinin yanında | Dikey sürgüler, tuşlar | Cümledeki kelimeler |
| Gösterişli an | Şeridin iki ucu adaya takılır, ışık adadan yayılır | Kamera nesnenin içine girer | Ölçek günden saniyeye iner | Sahne seçilince bütün sürgüler kendi yürür | Senin kelimen Nyx'in cümlesine uçar |
| Ada | Şeridin ortasındaki şekil | Tavandan inen askılı levha | Eksenden bir kesit | Kanal adı şeridi | Tek cümle |

## Planı kurarken değişenler

- Konsol ile Gelişmiş'in ikisi de önce üstte ışık şeridi taşıyordu. Konsol'da şerit, sürgülerin üstündeki ölçü köprüsü oldu ve ince kaldı; asılı ışık yalnız Gelişmiş'te.
- Sohbet önce Komut gibi satır satır denetim gösteriyordu. Denetimler cümlenin içindeki kelimelere taşındı; ayrı sürgü ya da satır yok.
- Gün'de Kübra onayı önce sıradan bir pencereydi. Artık 60 saniyelik süre eksenin kendisidir.

## Sorulmadan varsayılanlar

- Işık her örnekte bağlı değilken başlar, çünkü bağlamak karşılaştırılacak işlerden biri.
- Çalan uygulama, şarkılar, klasörler, geçmiş ve ölçümler örnek veridir. Tarayıcı bilgisayarı duyamaz ve ölçemez.
- Nyx'in sesi yoktur; konuşması yazıyla ve ağzıyla gösterilir. Konuşurken duyduğu cümleler de örnektir.
- Çakar bilerek yok: ışık hiçbir yerde saniyede üçten çok parlamaz.
- Adresin sonuna `?saat=21:10` eklemek örneği o saatte, `?bagli=1` eklemek ışık bağlıyken açar. Ekran görüntüleri böyle çekildi.
