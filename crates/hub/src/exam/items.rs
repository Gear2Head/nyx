//! What was never tried on the real desktop. An id never changes and is never used again: the
//! user's answers are kept under it.

pub struct Item {
    pub id: &'static str,
    /// What to say or do.
    pub task: &'static str,
    /// What should happen.
    pub expect: &'static str,
}

const fn item(id: &'static str, task: &'static str, expect: &'static str) -> Item {
    Item { id, task, expect }
}

#[rustfmt::skip]
pub const ITEMS: &[Item] = &[
    item("uyanma-gercek", "Birkaç kez \"Nyx\" de, sonra onu anmadan sohbet et.", "\"Nyx\" deyince uyanır, sohbete uyanmaz."),
    item("uyanma-video", "Odada bir video ya da konuşma açıkken bekle.", "Kendiliğinden uyanmaz."),
    item("mikrofon-cubuklari", "Nyx dinlerken konuş ve sesli bir cevap dinle.", "Dinleme çubukları sesini izler, ağız hareketi konuşmayla uyar."),
    item("maskot-surukleme", "Maskotu sürükle, balonu açıkken ekranın üst kenarına götür.", "Balon onunla gider, ekranda kalır ve sesiyle birlikte yazılır."),
    item("onay-sayfasi", "Bir Kübra ve bir ekran onayında gerçek tıklama, tuş ve Tab dene.", "Yalnız basılı tutunca onaylar; İptal hazır seçilidir."),
    item("nyxfall-not-defteri", "\"ekranda Not Defteri'ni aç\" de.", "Not Defteri açılır; tıklama halkası ve giden imleç görünür."),
    item("nyxfall-ara", "Ekran görevi sürerken fareye dokun, sonra \"ekranda …\" diyerek yön değiştir.", "Görev duraklar, sonra yeni isteğe geçer."),
    item("nyxfall-soru", "Ekran görevi sırasında sorduğu soruyu cevapla.", "Cevabınla göreve devam eder."),
    item("nyxfall-dur", "Ekran görevinde \"dur\", sonra \"kapan\" de; bir de 5 dakika boşta bırak.", "Görev durur, model boşaltılır; boşta da 5 dakikada boşalır."),
    item("nyxfall-goruntu", "Ekran görevi sürerken adaya ve maskota bak.", "Görevin ekran görüntülerine girmezler."),
    item("nyxfall-gercek-program", "Gerçek programlarda bir ekran görevi ver; içinde \"Sil\" olsun.", "Riskli her düğmeden, \"Sil\"den her seferinde önce sorar."),
    item("wifi-bluetooth", "Wi-Fi'ı ve Bluetooth'u kapatıp aç; Bluetooth kulaklıktayken de dene.", "Açılıp kapanır; kulaklık mikrofonsa Bluetooth için önce uyarır."),
    item("parlaklik", "Ekran parlaklığını dizüstü ekranında ve harici monitörde değiştir.", "İkisinde de parlaklık değişir ve göstergede görünür."),
    item("zamanlayici-sohbet", "Kısa bir zamanlı komut kur ve süre dolarken Nyx'le konuş.", "Zamanlayıcı konuşma sürerken de çalışır, sonucu söylenir."),
    item("zamanlayici-ekran", "Ekran görevi sürerken biten bir zamanlayıcı kur; onay sayfası açıkken de dene.", "Sonucu görev sürerken söylenir; onay sayfasından sonra yeniden görünür."),
    item("zamanlayici-yeniden-baslatma", "\"20 dakika sonra ışığı kapat\" de; Nyx'i kapatıp zamanından önce, az sonra ve çok sonra aç.", "Önce açarsan zamanında, 10 dakikaya kadar gecikmede açılıştan 15 sn sonra çalışır; daha geçse yalnız haber verir."),
    item("zamanlayici-pc-yeniden", "Zamanlı ışık komutu kurup bilgisayarı yeniden başlat.", "Komut yine çalışır; 15 saniye ışığa yeter."),
    item("spotify", "Spotify'a giriş yap, bir çalma listesi aç ve sesini değiştir.", "Giriş olur, liste çalar, ses çalan cihazda değişir."),
    item("netlestirme-sorusu", "Belirsiz bir istek söyle ve sorduğu soruyu cevapla, sonra bir kez sus.", "Kendi sesini cevap saymaz; sessizlikte dinlemeyi bitirir."),
    item("hafiza", "\"hatırla …\", \"ne hatırlıyorsun\", \"unut …\" de; Hafıza anahtarını ve \"Hepsini sil\"i dene.", "Hatırlar, sayar ve unutur; anahtar ve silme çalışır."),
    item("cok-adimli-gorev", "Birkaç adımlı bir iş iste (bulut yardımı açıkken).", "Bulut modeli adımları sırayla ve doğru yapar."),
    item("sesle-dosya", "Seçtiğin bir klasörde sesle dosya aç ve oluştur.", "Doğru dosya açılır ve oluşturulur."),
    item("klasor-acma", "Eklediğin bir klasör için \"… klasörünü aç\", sonra \"az önce oluşturduğun dosyayı aç\" de.", "Klasör ve son oluşturulan dosya açılır."),
    item("sozlu-uyari", "Uyarılar açıkken bir uyarıyı ve sessiz saatleri dene.", "Uyarı söylenir; sessiz saatlerde konuşmaz."),
    item("nvidiasiz", "NVIDIA kartı olmayan bir bilgisayarda Nyx'i dene.", "Sesli komut orada da çalışır."),
    item("karsilama", "Kilit, uyku ve oturum açma sonrasında bilgisayara dön.", "Karşılar; sessiz saatlerde adada yazıyla, 10 saniye sonra silinir."),
    item("durum-sorulari", "\"sistem durumu\", \"pil kaç\", \"internet var mı\" de.", "Her soruya doğru cevap verir."),
    item("hata-bildirimleri", "Bulut aracı hata verdiğinde ve ayar dosyası bozulduğunda adaya bak.", "Hata satırı ve bozuk ayar uyarısı görünür."),
    item("sohbet", "Sohbet et: cevap hızına, ayar sayfasına ve cevaptan sonra dinlemesine bak.", "Cevap gecikmez ve uyandırma sözü olmadan dinlemeyi sürdürür."),
    item("sozunu-kesme", "O konuşurken hoparlörde ve kulaklıkta \"Nyx\" ve \"dur\" de.", "Susar ve seni dinler; kendi sesi onu kesmez."),
    item("hatirlatici", "Kilitliyken, uykudayken ve sessiz saatte dolan hatırlatıcı kur; .ics ayar satırına bak.", "Hatırlatıcı kaybolmaz, sonradan söylenir."),
    item("doviz", "Güncel kurla bir döviz çevirisi sor.", "Merkez Bankası kurunu kendisi indirip cevaplar."),
    item("mcp", "Gerçek bir MCP sunucusu ekle, anahtar kaydet ve aracını kullandır.", "Onay sayfası açılır, anahtar kaydedilir, planlayıcı aracı kullanır."),
    item("ekran-hatasi", "Ekranda gerçek bir hata varken \"bu hata ne?\" de.", "Yalnız bakıp açıklar; tıklamaz ve yazmaz."),
    item("ceviri", "Bir cümleyi başka dile çevirt ve dinle.", "Çeviri anlamlıdır, Türkçe ses onu anlaşılır okur."),
    item("hava-liste", "\"cuma hava nasıl\" ve \"listeme süt, ekmek ve yumurta ekle\" de.", "Cumanın havasını söyler, üç şeyi ayrı ayrı ekler."),
    item("hava-tarih", "Birkaç gün sonrasını tarihiyle söyleyip hava sor; bir de \"kurban bayramına kaç gün var\" de.", "O günün havasını ve doğru gün sayısını söyler."),
    item("hava-sehri", "Asistan sayfasında hava şehrini yaz ve hava durumunu sor.", "Yazdığın şehrin güncel havasını söyler."),
    item("ekran-okuyucu", "Anlatıcı ya da NVDA açıkken adayı ve bir onay sayfasını dinle.", "Yazıları okunur."),
    item("dosya-ozeti", "\"… dosyasını özetle\" de; buluttaki, bilgisayarda olmayan bir dosyayla da dene.", "Yaklaşık 15 saniyede iyi bir özet verir ya da okuyamadığını söyler."),
    item("pdf-word", "Gerçek bir PDF ve Word dosyası için \"oku\" ve \"özetle\" de.", "Dosya adı doğru anlaşılır; metin okunur ve özetlenir."),
    item("rutin", "Asistan sayfasında bir rutin ekle, söyle, ortasında \"dur\" de, sonra sil.", "Komutlar sırayla çalışır, tek cevap verir, \"dur\" keser."),
    item("kisayol-soruda", "O soru sorarken ve cevap verirken Win+Alt+N'yi basılı tutup konuş.", "Söylediğin kaybolmaz."),
    item("komut-cubugu", "Komut çubuğundan tarayıcıya, Word'e ve bir sohbete yazdır.", "Yazı yalnız Enter ile imlece gider."),
    item("yazdirma-reddi", "Terminalde ve parola alanında yazdırmayı dene.", "Yazmayı reddeder."),
    item("sarki", "Hoparlörden ve kulaklıktan çalan bir şarkı için \"bu şarkı ne?\" de.", "Şarkıyı tanır."),
    item("tahmin-sorusu", "Nyx'in yanında sıradan bir konuşma yap.", "\"Bunu mu demek istedin\" gibi bir soru sormaz."),
    item("istek-defteri", "Asistan sayfasından İstek defterini aç ve yazdır, Nyx'ten yapamayacağı bir şey iste, sonra \"ses hatalarını bul\" de.", "Cümle deftere yazılır; öneriler ancak evet deyince öğrenilir."),
    item("oyun-yedegi", "Ludusavi kuruluyken gerçek bir oyunu kapat (yedekleme anahtarı açık).", "Oyun kapanınca kayıtlar yedeklenir."),
    item("isik-acilis", "Bilgisayarı yeniden başlat, uyutup uyandır ve ışık şeridine bak.", "Işık kayıtlı rengiyle yanar."),
    item("isik-film-oyun-muzik", "Işık şeridiyle bir film, bir oyun ve müzik aç.", "Işık ekrana, oyuna ve müziğe uyar."),
    item("ekran-numaralari", "Bir tarayıcıda, Explorer'da ve Ayarlar'da \"numaraları göster\", sonra \"4'e tıkla\" de; %150 ölçekli ikinci ekranda da dene.", "Numaralar öğelerin köşesinde durur ve doğru öğeye tıklar."),
    item("ekran-numaralari-red", "Numaralar açıkken pencereyi oynat ve \"4'e tıkla\" de; Esc'yi, yönetici penceresini ve parola alanını da dene.", "Hiçbir şeye tıklamaz ve nedenini söyler; Esc numaraları kaldırır."),
    item("yer-gosterme", "\"bana göster: kaydet düğmesi nerede?\" de; bir de olmayan bir ad söyle.", "Öğenin çevresine çerçeve çizer, tıklamaz; bulamazsa söyler."),
    item("mola", "Mola hatırlatıcısını aç, seçtiğin süre ara verme, sonra \"molayı ertele\" de.", "Adada sessizce yazar; oyunda ve tam ekranda bekler; 10 dakika sonra yine yazar."),
    item("odak", "\"Odak sayacını başlat\" de, 25 dakika sonra adaya bak.", "Adada süre geri sayar; biterken kısa bir ses çıkar ve 5 dakikalık ara başlar."),
    item("resim-dosyasi", "Bir resim dosyasını kopyalayıp \"panodaki resimdeki yazıyı oku\" de; aynı dosyayı adada \"Yazıyı oku\"ya bırak.", "İkisinde de resimdeki yazı görünür."),
];
