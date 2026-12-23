//! Weather outside the player's window, for the Home world. Nothing here runs
//! until the player follows the local weather, and the service only ever gets
//! a place rounded to about ten kilometres.
use crate::errors::{expected, AppError, AppResult};
use crate::storage::LauncherState;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tauri::State;
#[cfg(windows)]
use tauri_plugin_opener::OpenerExt;

const FORECAST: &str = "https://api.open-meteo.com/v1/forecast";
const PLACES: &str = "https://geocoding-api.open-meteo.com/v1/search";
const MAX_ANSWER: usize = 256 * 1024;
const SOON: i64 = 2 * 60 * 60;
pub(crate) const KINDS: [&str; 10] = [
    "clear", "clouds", "overcast", "fog", "rain", "downpour", "storm", "sleet", "snow", "blizzard",
];

/// A town the player chose. Without one, Windows says where this computer is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherPlace {
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
}

impl WeatherPlace {
    pub(crate) fn valid(&self) -> bool {
        !self.name.trim().is_empty()
            && self.name.chars().count() <= 80
            && on_earth(self.latitude, self.longitude)
    }
}

fn on_earth(latitude: f64, longitude: f64) -> bool {
    (-90. ..=90.).contains(&latitude) && (-180. ..=180.).contains(&longitude)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundPlace {
    #[serde(flatten)]
    place: WeatherPlace,
    region: String,
}

/// Where Windows says this computer is, rounded like everything else.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct WeatherPosition {
    latitude: f64,
    longitude: f64,
}

/// Rain or snow that starts or ends within two hours.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherChange {
    starts: bool,
    kind: &'static str,
    at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalWeather {
    kind: &'static str,
    /// Degrees Celsius.
    temperature: f64,
    /// Kilometres per hour.
    wind: f64,
    day: bool,
    sunrise: Option<i64>,
    sunset: Option<i64>,
    /// The time zone of the place, which need not be the one of this computer.
    zone: Option<String>,
    change: Option<WeatherChange>,
}

/// The WMO weather codes the service uses.
fn kind(code: i64) -> Option<&'static str> {
    Some(match code {
        0 | 1 => "clear",
        2 => "clouds",
        3 => "overcast",
        45 | 48 => "fog",
        51 | 53 | 55 | 61 | 63 | 80 | 81 => "rain",
        65 | 82 => "downpour",
        56 | 57 | 66 | 67 => "sleet",
        71 | 73 | 77 | 85 => "snow",
        75 | 86 => "blizzard",
        95 | 96 | 99 => "storm",
        _ => return None,
    })
}

fn wet(kind: &str) -> bool {
    !matches!(kind, "clear" | "clouds" | "overcast" | "fog")
}

fn forecast(answer: &Value, now: i64) -> Option<LocalWeather> {
    let current = &answer["current"];
    let present = kind(current["weather_code"].as_i64()?)?;
    let first = |name: &str| answer["daily"][name][0].as_i64();
    let steps: Vec<(i64, &str)> = answer["minutely_15"]["time"]
        .as_array()
        .into_iter()
        .flatten()
        .zip(answer["minutely_15"]["weather_code"].as_array().into_iter().flatten())
        .filter_map(|(at, code)| Some((at.as_i64()?, kind(code.as_i64()?)?)))
        .collect();
    // One stray quarter of an hour is noise, not a change worth telling.
    let change = steps
        .windows(2)
        .find(|pair| pair[0].0 > now && pair.iter().all(|step| wet(step.1) != wet(present)))
        .filter(|pair| pair[0].0 <= now + SOON)
        .map(|pair| WeatherChange {
            starts: !wet(present),
            kind: if wet(present) { present } else { pair[0].1 },
            at: pair[0].0,
        });
    Some(LocalWeather {
        kind: present,
        temperature: current["temperature_2m"].as_f64()?,
        wind: current["wind_speed_10m"].as_f64().unwrap_or(0.).max(0.),
        day: current["is_day"].as_i64() != Some(0),
        sunrise: first("sunrise"),
        sunset: first("sunset"),
        zone: answer["timezone"].as_str().map(str::to_owned),
        change,
    })
}

fn places(answer: &Value) -> Vec<FoundPlace> {
    let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_owned();
    answer["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let place = WeatherPlace {
                name: text(&entry["name"]),
                latitude: coarse(entry["latitude"].as_f64()?),
                longitude: coarse(entry["longitude"].as_f64()?),
            };
            let mut region = Vec::new();
            for part in ["admin2", "admin1", "country"].map(|name| text(&entry[name])) {
                if !part.is_empty() && part != place.name && !region.contains(&part) {
                    region.push(part);
                }
            }
            place.valid().then(|| FoundPlace { place, region: region.join(", ") })
        })
        .collect()
}

/// About ten kilometres: enough for the weather, too coarse for an address.
fn coarse(degrees: f64) -> f64 {
    (degrees * 10.).round() / 10.
}

fn unavailable() -> AppError {
    AppError::new("weather.unavailable")
}

fn client(state: &LauncherState) -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder()
        .user_agent(concat!("VoxelightLauncher/", env!("CARGO_PKG_VERSION"), " (Tauri desktop)"))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none());
    crate::network::for_state_builder(state, builder)?
        .build()
        .map_err(|error| error.to_string())
}

async fn ask(client: &reqwest::Client, url: &str, query: &[(&str, String)]) -> AppResult<Value> {
    let mut answer = client.get(url).query(query).send().await.map_err(|_| unavailable())?;
    if !answer.status().is_success() {
        return Err(unavailable());
    }
    let mut body = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(|_| unavailable())? {
        if body.len() + part.len() > MAX_ANSWER {
            return Err(unavailable());
        }
        body.extend_from_slice(&part);
    }
    serde_json::from_slice(&body).map_err(|_| unavailable())
}

/// Apart from the request, because Windows may first ask the player, and by the
/// time they answer they may have chosen another weather.
#[tauri::command]
pub async fn weather_position() -> AppResult<WeatherPosition> {
    let (latitude, longitude) =
        tokio::task::spawn_blocking(locate).await.map_err(|_| unavailable())??;
    Ok(WeatherPosition { latitude: coarse(latitude), longitude: coarse(longitude) })
}

#[tauri::command]
pub async fn local_weather(
    state: State<'_, Arc<LauncherState>>,
    latitude: f64,
    longitude: f64,
) -> AppResult<LocalWeather> {
    if !on_earth(latitude, longitude) {
        return Err(unavailable());
    }
    let client = client(&state).map_err(expected)?;
    let query = [
        ("latitude", coarse(latitude).to_string()),
        ("longitude", coarse(longitude).to_string()),
        ("current", "temperature_2m,weather_code,is_day,wind_speed_10m".into()),
        ("minutely_15", "weather_code".into()),
        ("forecast_minutely_15", "10".into()),
        ("daily", "sunrise,sunset".into()),
        ("forecast_days", "1".into()),
        ("timezone", "auto".into()),
        ("timeformat", "unixtime".into()),
    ];
    let answer = ask(&client, FORECAST, &query).await?;
    forecast(&answer, chrono::Utc::now().timestamp()).ok_or_else(unavailable)
}

#[tauri::command]
pub async fn find_weather_places(
    state: State<'_, Arc<LauncherState>>,
    name: String,
    language: String,
) -> AppResult<Vec<FoundPlace>> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Ok(Vec::new());
    }
    let client = client(&state).map_err(expected)?;
    let language = language.split('-').next().unwrap_or("en").to_owned();
    let query = [("name", name.to_owned()), ("count", "6".into()), ("language", language)];
    Ok(places(&ask(&client, PLACES, &query).await?))
}

#[tauri::command]
pub fn open_location_settings(app: tauri::AppHandle) {
    #[cfg(windows)]
    if let Err(error) = app.opener().open_url("ms-settings:privacy-location", None::<&str>) {
        eprintln!("[voxelight/weather] 无法打开 Windows 定位设置：{error}");
    }
}

/// Windows asks the player itself, and keeps the answer in its own settings.
#[cfg(windows)]
fn locate() -> AppResult<(f64, f64)> {
    use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator};
    use windows::Foundation::TimeSpan;

    let hours = |count: i64| TimeSpan { Duration: count * 60 * 60 * 10_000_000 };
    let seconds = |count: i64| TimeSpan { Duration: count * 10_000_000 };
    let failed = |error: windows::core::Error| {
        eprintln!("[voxelight/weather] Windows 定位失败：{error}");
        AppError::new("weather.locationUnavailable")
    };
    let access = Geolocator::RequestAccessAsync().and_then(|answer| answer.join()).map_err(failed)?;
    if access == GeolocationAccessStatus::Denied {
        return Err(AppError::new("weather.locationDenied"));
    }
    let position = Geolocator::new()
        .and_then(|locator| locator.GetGeopositionAsyncWithAgeAndTimeout(hours(3), seconds(15)))
        .and_then(|answer| answer.join())
        .and_then(|found| found.Coordinate())
        .and_then(|found| found.Point())
        .and_then(|found| found.Position())
        .map_err(failed)?;
    Ok((position.Latitude, position.Longitude))
}

#[cfg(not(windows))]
fn locate() -> AppResult<(f64, f64)> {
    Err(AppError::new("weather.locationUnavailable"))
}

#[cfg(test)]
#[path = "weather-tests.rs"]
mod tests;
