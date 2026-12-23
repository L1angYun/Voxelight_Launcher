use super::*;
use serde_json::json;
use std::io::{Read, Write};

const NOW: i64 = 1_798_027_668;

fn answer(present: i64, later: &[i64]) -> Value {
    json!({
        "current": { "temperature_2m": 7.7, "weather_code": present, "is_day": 0, "wind_speed_10m": 8.2 },
        "minutely_15": {
            "time": (0..later.len() as i64).map(|step| 1_798_027_200 + step * 900).collect::<Vec<_>>(),
            "weather_code": later,
        },
        "daily": { "sunrise": [1_797_979_764], "sunset": [1_798_016_208] },
        "timezone": "Asia/Shanghai",
    })
}

#[test]
fn aurora_reads_the_weather_outside() {
    let weather = forecast(&answer(3, &[3; 10]), NOW).unwrap();
    assert_eq!((weather.kind, weather.temperature, weather.wind, weather.day), ("overcast", 7.7, 8.2, false));
    assert_eq!((weather.sunrise, weather.sunset), (Some(1_797_979_764), Some(1_798_016_208)));
    assert_eq!((weather.zone.as_deref(), weather.change), (Some("Asia/Shanghai"), None));
    assert!(forecast(&json!({"error": true}), NOW).is_none());
    assert!(forecast(&answer(12, &[]), NOW).is_none());
}

#[test]
fn every_weather_code_names_a_weather_the_world_can_show() {
    let codes = [0, 1, 2, 3, 45, 48, 51, 53, 55, 56, 57, 61, 63, 65, 66, 67, 71, 73, 75, 77, 80, 81, 82, 85, 86, 95, 96, 99];
    let named: std::collections::BTreeSet<_> = codes.iter().map(|code| kind(*code).unwrap()).collect();
    assert_eq!(named, KINDS.into_iter().collect());
}

#[test]
fn rain_that_starts_or_stops_soon_is_told_once_it_is_certain() {
    let change = |present, later: &[i64]| forecast(&answer(present, later), NOW).unwrap().change;
    let start = 1_798_027_200;
    assert_eq!(change(3, &[3, 3, 51, 61, 61]), Some(WeatherChange { starts: true, kind: "rain", at: start + 1800 }));
    assert_eq!(change(73, &[73, 73, 73, 3, 3]), Some(WeatherChange { starts: false, kind: "snow", at: start + 2700 }));
    assert_eq!(change(3, &[3, 51, 3, 3, 51]), None, "one quarter of an hour of drizzle");
    assert_eq!(change(3, &[3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 61, 61]), None, "more than two hours away");
    assert_eq!(change(3, &[61, 3, 3]), None, "already in the past");
    assert_eq!(change(61, &[65, 65, 95, 95]), None, "still rain");
}

#[test]
fn a_place_keeps_its_region_and_leaves_out_what_repeats_its_name() {
    let found = places(&json!({ "results": [
        { "name": "上海", "latitude": 31.22, "longitude": 121.45, "country": "中国", "admin1": "上海市", "admin2": "上海市" },
        { "name": "Aurora", "latitude": 39.72, "longitude": -104.83, "country": "United States", "admin1": "Colorado" },
        { "name": "Nowhere", "latitude": 139.72, "longitude": -104.83 },
        { "name": "", "latitude": 1.0, "longitude": 1.0 },
    ]}));
    assert_eq!((found[0].place.latitude, found[0].place.longitude), (31.2, 121.5));
    let told: Vec<_> = found.iter().map(|found| (found.place.name.as_str(), found.region.as_str())).collect();
    assert_eq!(told, [("上海", "上海市, 中国"), ("Aurora", "Colorado, United States")]);
    assert!(places(&json!({})).is_empty());
}

#[test]
fn only_a_coarse_position_leaves_the_computer() {
    let sent = [31.234_567, -104.861, 0.3 + 0.0001, -89.96].map(|degrees| coarse(degrees).to_string());
    assert_eq!(sent, ["31.2", "-104.9", "0.3", "-90"]);
    assert!(on_earth(-90., 180.) && !on_earth(95., 0.) && !on_earth(f64::NAN, 0.));
}

/// Answers one request and hands back what was asked.
fn serve(answer: Vec<u8>) -> (String, std::thread::JoinHandle<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let asked = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 2048];
        let read = stream.read(&mut request).unwrap();
        let _ = stream.write_all(&answer);
        String::from_utf8_lossy(&request[..read]).into_owned()
    });
    (url, asked)
}

fn reply(status: &str, body: &[u8]) -> Vec<u8> {
    [format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes(), body].concat()
}

#[test]
fn an_answer_the_service_cannot_give_is_one_plain_error() {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let query = [("name", "上海".to_owned())];
    let (url, asked) = serve(reply("200 OK", br#"{"results":[]}"#));
    assert_eq!(tauri::async_runtime::block_on(ask(&client, &url, &query)).unwrap(), json!({"results": []}));
    assert!(asked.join().unwrap().starts_with("GET /v1?name=%E4%B8%8A%E6%B5%B7 "));
    for bad in [reply("429 Too Many Requests", b"{}"), reply("200 OK", b"<html>"), reply("200 OK", &vec![b' '; MAX_ANSWER + 1])] {
        let (url, _asked) = serve(bad);
        assert_eq!(tauri::async_runtime::block_on(ask(&client, &url, &query)).unwrap_err().code, "weather.unavailable");
    }
}
