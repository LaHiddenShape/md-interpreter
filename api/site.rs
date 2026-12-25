//! Vercel function: every request of the site ends up here (see vercel.json).
//!
//! Run locally with `cargo run`: the Vercel runtime then listens on
//! http://localhost:3000 (or on the port given in VERCEL_DEV_PORT).

use vercel_runtime::{run, service_fn, Error, Request, Response, ResponseBody};

#[tokio::main]
async fn main() -> Result<(), Error> {
    run(service_fn(handler)).await
}

async fn handler(req: Request) -> Result<Response<ResponseBody>, Error> {
    let path = md_interpreter::request_path(req.uri().path(), req.uri().query());
    // The GitHub client is blocking: keep it off the async threads.
    let reply = tokio::task::spawn_blocking(move || md_interpreter::respond(&path)).await?;

    let mut response = Response::builder()
        .status(reply.status)
        .header("content-type", reply.content_type)
        .header("cache-control", reply.cache_control)
        .header("x-content-type-options", "nosniff");
    if let Some(location) = &reply.location {
        response = response.header("location", location);
    }
    Ok(response.body(ResponseBody::from(reply.body))?)
}
