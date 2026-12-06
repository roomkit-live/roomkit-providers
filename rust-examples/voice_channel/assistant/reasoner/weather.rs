//! The specialist's live weather tool. Only the place name and coordinates leave the machine.
use reqwest::Client;
use roomkit::{ChannelError, model::Metadata};
use roomkit_ai::{AiTool, Tool, ToolEntry, ToolError, ToolFuture, ToolResult};
use serde::{Deserialize, Serialize};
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
                "country": {"type": "string", "description": "Optional two-letter country code, e.g. CA"}
            },
            "required": ["city"]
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
                    ToolError::refused("Provide a city and optionally its two-letter country code.")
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
    let request = client
        .get(forecast)
        .query(&[("latitude", place.latitude), ("longitude", place.longitude)])
        .query(&[
            ("current", "temperature_2m,weather_code,wind_speed_10m"),
            (
                "daily",
                "temperature_2m_min,temperature_2m_max,precipitation_probability_max",
            ),
            ("forecast_days", "2"),
            ("timezone", "auto"),
        ]);
    let weather: Forecast = fetch(request).await?;
    tracing::debug!(target: "voice_channel::latency", "Open-Meteo weather received");
    let conditions = conditions(weather.current.weather_code);
    Ok(
        json!({"conditions":conditions, "source":"Open-Meteo", "city":place.name, "region":place.admin1, "country":place.country_code,
        "timezone":weather.timezone, "current":weather.current, "current_units":weather.current_units,
        "daily":weather.daily, "daily_units":weather.daily_units}),
    )
}

#[derive(Deserialize)]
struct Forecast {
    timezone: String,
    current: Current,
    current_units: Value,
    daily: Value,
    daily_units: Value,
}

#[derive(Deserialize, Serialize)]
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
            json!({"timezone":"America/Toronto", "current":{"time":"2025-12-05T09:00","temperature_2m":-1,"wind_speed_10m":2,"weather_code":71}, "current_units":{}, "daily":{}, "daily_units":{}}).to_string()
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
        };
        let found = lookup(&client, &city, &forecast, request("Québec")).await?;
        assert_eq!(found["city"], "Quebec City");
        assert_eq!(found["conditions"], "snow");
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
