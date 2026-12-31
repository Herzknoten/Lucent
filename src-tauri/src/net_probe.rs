//! Captive-portal check, the way Windows' own NCSI does it: fetch Microsoft's connect-test page
//! without following redirects. The exact text back means the internet is reachable; a redirect or
//! any other page means a hotel / airport / café network is intercepting traffic until the user
//! signs in on its web page. Opening `PORTAL_TRIGGER` in the browser then lands on that page.
//!
//! Run only while the Wi-Fi list is open (again every few seconds until the answer is « online »), never otherwise: the
//! bar's own mark comes from Windows' connectivity level (win32/telemetry.rs, `wifi_access`), which sends nothing.

use std::time::Duration;

use once_cell::sync::Lazy;
use serde::Serialize;

const PROBE_URL: &str = "http://www.msftconnecttest.com/connecttest.txt";
const PROBE_BODY: &str = "Microsoft Connect Test";
/// What Windows opens for a captive portal: the network redirects it to its sign-in page. The UI opens
/// it (src/components/SystemMenu.tsx, PORTAL_TRIGGER), kept here beside the probe it pairs with.
#[allow(dead_code)]
pub const PORTAL_TRIGGER: &str = "http://www.msftconnecttest.com/redirect";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reach {
    Online,
    /// A sign-in page stands between this PC and the internet.
    Portal,
    Offline,
}

/// The verdict for one probe answer.
pub fn classify(status: u16, body: &str) -> Reach {
    if status == 200 && body.trim() == PROBE_BODY {
        Reach::Online
    } else {
        // A redirect (302 to the portal), a login page served as 200, or a block page.
        Reach::Portal
    }
}

static CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        // A connection kept from before the sign-in would go on answering with the portal's page.
        .pool_max_idle_per_host(0)
        .user_agent("Microsoft NCSI")
        .build()
        .expect("static client")
});

pub async fn check() -> Reach {
    let Ok(resp) = CLIENT.get(PROBE_URL).send().await else { return Reach::Offline };
    let status = resp.status().as_u16();
    // A portal page can be large: the verdict needs only the start.
    let body = resp.text().await.unwrap_or_default();
    classify(status, body.get(..body.len().min(256)).unwrap_or(&body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_test_page_means_online() {
        assert_eq!(classify(200, "Microsoft Connect Test"), Reach::Online);
        assert_eq!(classify(200, "Microsoft Connect Test\r\n"), Reach::Online);
        assert_eq!(classify(302, ""), Reach::Portal);
        assert_eq!(classify(200, "<html>Welcome to Airport WiFi, accept the terms</html>"), Reach::Portal);
        assert_eq!(classify(511, ""), Reach::Portal);
    }
}
