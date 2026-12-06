//! The specialist's live weather tool. Only the place name and coordinates leave the machine.
use reqwest::Client;
use roomkit::{ChannelError, model::Metadata};
use roomkit_ai::{AiTool, Tool, ToolEntry, ToolError, ToolFuture, ToolResult};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

const GEOCODE: &str = "https://geocoding-api.open-meteo.com/v1/search";
const FORECAST: &str = "https://api.open-meteo.com/v1/forecast";

pub(super) fn tool() -> Result<ToolEntry, ChannelError> {
    let client = Client::builder()
        .tls_backend_preconfigured(roomkit_providers_http::tls_config()?)
        .https_only(true)
        .timeout(Duration::from_secs(10))
        .build()?;
    let definition = AiTool {
        parameters: json!({
            "type": "object",
            "properties": {
                "city": {"type": "string", "description": "City name only"},
                "country": {"type": "string", "description": "Optional two-letter country code, e.g. CA"},
                "period": {"type": "string", "enum": ["current", "today", "tomorrow", "all"], "description": "The period the caller asked about. Use all to compare days."}
            },
            "required": ["city", "period"]
        }),
        ..AiTool::new(
            "get_weather",
            "Get current weather and today's and tomorrow's forecast for a city, from Open-Meteo.",
        )?
    };
    Ok(ToolEntry::Tool(Arc::new(Weather { client, definition })))
}

struct Weather {
    client: Client,
    definition: AiTool,
}

#[derive(Deserialize)]
struct Place {
    name: String,
    admin1: Option<String>,
    country_code: String,
    latitude: f64,
    longitude: f64,
}

#[derive(Deserialize)]
struct Places {
    #[serde(default)]
    results: Vec<Place>,
}

#[derive(Deserialize)]
struct Request {
    city: String,
    country: Option<String>,
    period: Period,
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Period {
    Current,
    Today,
    Tomorrow,
    All,
}

impl Tool for Weather {
    fn definition(&self) -> AiTool {
        self.definition.clone()
    }

    fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
        let client = self.client.clone();
        Box::pin(async move {
            if name != "get_weather" {
                return Err(ToolError::unserved(name));
            }
            let request: Request =
                serde_json::from_value(Value::Object(arguments)).map_err(|_| {
                    ToolError::refused(
                        "Provide a city and a period (current, today, tomorrow, or all).",
                    )
                })?;
            lookup(&client, GEOCODE, FORECAST, request)
                .await
                .map(ToolResult::Json)
        })
    }
}

async fn lookup(
    client: &Client,
    geocode: &str,
    forecast: &str,
    request: Request,
) -> Result<Value, ToolError> {
    let city = request.city.trim();
    if city.is_empty() || city.chars().count() > 150 {
        return Err(ToolError::refused(
            "Provide a city name (1 to 150 characters).",
        ));
    }
    let mut search = client.get(geocode).query(&[("name", city), ("count", "1")]);
    if let Some(country) = request.country {
        let code = country.trim();
        if code.len() != 2 || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Err(ToolError::refused("Use a two-letter country code."));
        }
        search = search.query(&[("countryCode", code.to_ascii_uppercase())]);
    }
    tracing::debug!(target: "voice_channel::latency", "Reasoner requested Open-Meteo weather");
    let places: Places = fetch(search).await?;
    let place = places
        .results
        .into_iter()
        .next()
        .ok_or_else(|| ToolError::refused("City not found. Ask for the city and country."))?;
    let period = request.period;
    let request = client
        .get(forecast)
        .query(&[("latitude", place.latitude), ("longitude", place.longitude)])
        .query(&[
            ("current", "temperature_2m,weather_code,wind_speed_10m"),
            (
                "daily",
                "temperature_2m_min,temperature_2m_max,precipitation_probability_max,weather_code",
            ),
            ("forecast_days", "2"),
            ("temperature_unit", "celsius"),
            ("wind_speed_unit", "kmh"),
            ("timezone", "auto"),
        ]);
    let weather: Forecast = fetch(request).await?;
    tracing::debug!(target: "voice_channel::latency", "Open-Meteo weather received");
    Ok(weather.for_period(&place, period))
}

#[derive(Deserialize)]
struct Forecast {
    timezone: String,
    current: Current,
    daily: Daily,
}

#[derive(Deserialize)]
struct Daily {
    time: [String; 2],
    temperature_2m_min: [Option<f64>; 2],
    temperature_2m_max: [Option<f64>; 2],
    precipitation_probability_max: [Option<u8>; 2],
    weather_code: [Option<u8>; 2],
}

impl Forecast {
    fn for_period(&self, place: &Place, period: Period) -> Value {
        let mut report = Metadata::from_iter([
            ("source".into(), json!("Open-Meteo")),
            ("city".into(), json!(place.name)),
            ("region".into(), json!(place.admin1)),
            ("country".into(), json!(place.country_code)),
            ("timezone".into(), json!(self.timezone)),
        ]);
        if matches!(period, Period::All | Period::Current) {
            report.insert("current".into(), json!({
                "time": self.current.time, "conditions": conditions(self.current.weather_code),
                "temperature_celsius": self.current.temperature_2m, "wind_kmh": self.current.wind_speed_10m
            }));
        }
        // Open-Meteo returns parallel arrays starting on the city's local date.
        // Keep a date, its measurements and its sky conditions together for the model.
        for (index, (day, name)) in [(Period::Today, "today"), (Period::Tomorrow, "tomorrow")]
            .into_iter()
            .enumerate()
        {
            if period == Period::All || period == day {
                let daily = &self.daily;
                report.insert(name.into(), json!({
                    "date": daily.time.get(index),
                    "low_celsius": daily.temperature_2m_min.get(index),
                    "high_celsius": daily.temperature_2m_max.get(index),
                    "precipitation_probability_percent": daily.precipitation_probability_max.get(index),
                    "conditions": conditions(daily.weather_code.get(index).copied().flatten())
                }));
            }
        }
        Value::Object(report)
    }
}

#[derive(Deserialize)]
struct Current {
    time: String,
    temperature_2m: Option<f64>,
    weather_code: Option<u8>,
    wind_speed_10m: Option<f64>,
}

// WMO weather interpretation codes used by Open-Meteo.
fn conditions(code: Option<u8>) -> Option<&'static str> {
    Some(match code? {
        0 => "clear sky",
        1 => "mainly clear",
        2 => "partly cloudy",
        3 => "overcast",
        45 | 48 => "fog",
        51 | 53 | 55 => "drizzle",
        56 | 57 => "freezing drizzle",
        61 | 63 | 65 => "rain",
        66 | 67 => "freezing rain",
        71 | 73 | 75 | 77 => "snow",
        80..=82 => "rain showers",
        85 | 86 => "snow showers",
        95 => "thunderstorm",
        96 | 99 => "thunderstorm with hail",
        _ => return None,
    })
}

async fn fetch<T: serde::de::DeserializeOwned>(
    request: reqwest::RequestBuilder,
) -> Result<T, ToolError> {
    let response = request
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| {
            ToolError::refused("Open-Meteo is unavailable. Tell the caller the lookup failed.")
        })?;
    response
        .json()
        .await
        .map_err(|_| ToolError::refused("Open-Meteo returned an unreadable response."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::Query, http::StatusCode, routing::get};
    use std::collections::HashMap;

    #[test]
    fn a_request_must_select_a_forecast_period() {
        assert!(serde_json::from_value::<Request>(json!({"city":"Boston"})).is_err());
        let request =
            serde_json::from_value::<Request>(json!({"city":"Boston", "period":"tomorrow"}))
                .unwrap();
        assert!(request.period == Period::Tomorrow);
    }

    #[tokio::test]
    async fn weather_uses_the_selected_coordinates_and_reports_lookup_failures()
    -> Result<(), ChannelError> {
        let api = Router::new().route("/city", get(|Query(q): Query<HashMap<String, String>>| async move {
            assert_eq!(q.get("countryCode").map(String::as_str), Some("CA"));
            if q.get("name").is_some_and(|name| name == "Québec") {
                json!({"results":[{"name":"Quebec City","country_code":"CA","latitude":46.8,"longitude":-71.2}]}).to_string()
            } else { json!({}).to_string() }
        })).route("/forecast", get(|Query(q): Query<HashMap<String, String>>| async move {
            assert_eq!(q.get("latitude").map(String::as_str), Some("46.8"));
            assert_eq!(q.get("longitude").map(String::as_str), Some("-71.2"));
            json!({"timezone":"America/Toronto", "current":{"time":"2025-12-05T09:00","temperature_2m":-1,"wind_speed_10m":2,"weather_code":71}, "daily":{"time":["2025-12-05","2025-12-06"],"temperature_2m_min":[-5.0,-2.0],"temperature_2m_max":[1.0,3.5],"precipitation_probability_max":[90,12],"weather_code":[71,0]}}).to_string()
        })).route("/unavailable", get(|| async { StatusCode::SERVICE_UNAVAILABLE }));
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = socket.local_addr()?;
        let server = tokio::spawn(axum::serve(socket, api).into_future());
        let client = Client::builder()
            .no_proxy()
            .tls_backend_preconfigured(roomkit_providers_http::tls_config()?)
            .build()?;
        let city = format!("http://{addr}/city");
        let forecast = format!("http://{addr}/forecast");
        let request = |name: &str| Request {
            city: name.into(),
            country: Some("ca".into()),
            period: Period::All,
        };
        let found = lookup(&client, &city, &forecast, request("Québec")).await?;
        assert_eq!(found["city"], "Quebec City");
        assert_eq!(found["current"]["conditions"], "snow");
        assert_eq!(found["today"]["date"], "2025-12-05");
        let mut tomorrow = request("Québec");
        tomorrow.period = Period::Tomorrow;
        let report = lookup(&client, &city, &forecast, tomorrow).await?;
        assert!(report.get("current").is_none());
        assert!(report.get("today").is_none());
        assert_eq!(
            report["tomorrow"],
            json!({"date":"2025-12-06","low_celsius":-2.0,"high_celsius":3.5,
            "precipitation_probability_percent":12,"conditions":"clear sky"})
        );
        assert!(
            lookup(&client, &city, &forecast, request("missing"))
                .await
                .is_err()
        );
        assert!(
            lookup(
                &client,
                &city,
                &format!("http://{addr}/unavailable"),
                request("Québec")
            )
            .await
            .is_err()
        );
        server.abort();
        Ok(())
    }
}
