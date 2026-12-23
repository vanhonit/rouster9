//! The outbound proxy of the settings page (src/lib/network/outboundProxy.js), for every request
//! this server sends to the outside: each client here is built through [`through`].
//!
//! Stricter than the original, which goes out directly when the proxy fails or its address cannot
//! be read: here such a request fails, so the user's own address is never shown by accident. This
//! machine is always reached directly.
use std::sync::{PoisonError, RwLock};

use nr_db::js;
use reqwest::{ClientBuilder, NoProxy, Proxy, Url};
use serde_json::Value;

const HERE: &str = "localhost,127.0.0.0/8,::1";

#[derive(Clone)]
enum Route {
    /// No proxy in the settings; the environment decides, as before.
    Unset,
    Proxy(Url, String),
    /// A proxy is wanted and cannot be used.
    Broken(String),
}

static ROUTE: RwLock<Route> = RwLock::new(Route::Unset);

fn text<'a>(settings: &'a Value, name: &str) -> &'a str {
    js::trim(settings[name].as_str().unwrap_or_default())
}

/// The address of an HTTP proxy. The message never repeats it: it may hold a password.
pub fn proxy_url(address: &str) -> Result<Url, String> {
    let url = Url::parse(js::trim(address)).ok();
    let url = url.filter(|url| ["http", "https"].contains(&url.scheme()) && url.has_host());
    url.ok_or_else(|| "The proxy URL must look like http://host:port".to_owned())
}

/// Whether the settings ask for a proxy; switched on without an address is not one yet.
pub fn is_wanted(settings: &Value) -> bool {
    js::truthy(&settings["outboundProxyEnabled"]) && !text(settings, "outboundProxyUrl").is_empty()
}

/// Takes over the saved settings, from the next request on.
pub fn apply(settings: &Value) {
    let route = if is_wanted(settings) {
        proxy_url(text(settings, "outboundProxyUrl")).map_or_else(Route::Broken, |url| {
            Route::Proxy(url, text(settings, "outboundNoProxy").to_owned())
        })
    } else {
        Route::Unset
    };
    set(route);
}

/// The settings could not be read: nothing may go out.
pub fn block() {
    set(Route::Broken("the settings could not be read".into()));
}

fn set(route: Route) {
    *ROUTE.write().unwrap_or_else(PoisonError::into_inner) = route;
}

/// Whether [`through`] follows the proxy of the settings.
pub fn is_applied() -> bool {
    let route = ROUTE.read().unwrap_or_else(PoisonError::into_inner);
    !matches!(*route, Route::Unset)
}

/// Sends the requests of a client over the proxy of the settings.
pub fn through(client: ClientBuilder) -> Result<ClientBuilder, String> {
    let route = ROUTE.read().unwrap_or_else(PoisonError::into_inner).clone();
    match route {
        Route::Unset => Ok(client),
        Route::Proxy(url, except) => over(client, url, &except),
        Route::Broken(why) => Err(format!("the outbound proxy cannot be used: {why}")),
    }
}

/// Sends the requests of a client over one proxy, except to this machine and `except`.
pub fn over(client: ClientBuilder, url: Url, except: &str) -> Result<ClientBuilder, String> {
    let proxy = Proxy::all(url).map_err(|_| "the proxy URL cannot be used".to_owned())?;
    let except = NoProxy::from_string(&format!("{HERE},{except}"));
    Ok(client.no_proxy().proxy(proxy.no_proxy(except)))
}
