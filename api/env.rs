use ts450_dashboard::{CookieJar, Config, Kv, build_env, http_client};
use vercel_runtime::{Error, Request, Response, ResponseBody, run, service_fn};

#[tokio::main]
async fn main() -> Result<(), Error> {
    run(service_fn(handler)).await
}

async fn handler(req: Request) -> Result<Response<ResponseBody>, Error> {
    let cookie_header = req
        .headers()
        .get("cookie")
        .and_then(|v| v.to_str().ok());
    let jar = CookieJar::parse(cookie_header);
    let cfg = Config::from_cookies(&jar);

    let client = http_client();
    let kv = Kv::from_env(client.clone());

    let data = build_env(&client, &kv, &cfg).await;
    let body = serde_json::to_string(&data)?;

    Ok(Response::builder()
        .status(200)
        .header("content-type", "application/json")
        .header("cache-control", "no-store")
        .body(ResponseBody::from(body))?)
}
