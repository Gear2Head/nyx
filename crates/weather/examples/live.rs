//! One live question: `cargo run -p nyx-weather --example live -- "Ankara'da hava nasıl"`.

fn main() -> Result<(), String> {
    let sentence = std::env::args()
        .nth(1)
        .unwrap_or("Ankara'da hava nasıl".into());
    let ask = nyx_weather::ask(&sentence).ok_or("hava sorusu değil")?;
    let places = nyx_weather::find(&ask.city.ok_or("cümlede şehir yok")?)?;
    for place in &places {
        println!("{place:?}");
    }
    let place = places.first().ok_or("böyle bir yer yok")?;
    let forecast = nyx_weather::forecast(place)?;
    println!("{forecast:?}");
    for day in [ask.day, nyx_weather::When::Tomorrow] {
        println!("{:?}", nyx_weather::say(place, day, &forecast));
    }
    Ok(())
}
