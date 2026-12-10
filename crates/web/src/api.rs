//! Thin JSON client for the upbeat-web API.

use common::ApiError;
use gloo_net::http::{Request, Response};
use serde::de::DeserializeOwned;
use serde::Serialize;

pub type ApiResult<T> = Result<T, String>;

async fn parse<T: DeserializeOwned>(resp: Response) -> ApiResult<T> {
    if resp.ok() {
        resp.json::<T>().await.map_err(|e| format!("bad response: {e}"))
    } else {
        let status = resp.status();
        match resp.json::<ApiError>().await {
            Ok(e) => Err(e.error),
            Err(_) => Err(format!("request failed ({status})")),
        }
    }
}

pub async fn get<T: DeserializeOwned>(url: &str) -> ApiResult<T> {
    let resp = Request::get(url).send().await.map_err(|e| e.to_string())?;
    parse(resp).await
}

pub async fn post<B: Serialize, T: DeserializeOwned>(url: &str, body: &B) -> ApiResult<T> {
    let resp = Request::post(url)
        .json(body)
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse(resp).await
}

pub async fn put<B: Serialize, T: DeserializeOwned>(url: &str, body: &B) -> ApiResult<T> {
    let resp = Request::put(url)
        .json(body)
        .map_err(|e| e.to_string())?
        .send()
        .await
        .map_err(|e| e.to_string())?;
    parse(resp).await
}

pub async fn delete<T: DeserializeOwned>(url: &str) -> ApiResult<T> {
    let resp = Request::delete(url).send().await.map_err(|e| e.to_string())?;
    parse(resp).await
}

pub fn enc(s: &str) -> String {
    js_sys::encode_uri_component(s).as_string().unwrap_or_default()
}
