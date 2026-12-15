//! The 404 log keeps the referrer and the user agent of the last visit to each missing address
//! (SEOPress PRO's 404 monitoring, feature 7, task MC-T17d-404): a visitor's headers reach the
//! log, and a later visit replaces them.

mod seo_support;

use mission_control_core::seo::not_found::{self, Settings};
use rocket::http::Header;
use seo_support::Site;

#[rocket::async_test]
async fn the_last_visit_to_a_missing_address_keeps_its_referrer_and_agent() {
    let site = Site::new().await;
    let mut settings = Settings::load(site.db()).await.unwrap();
    settings.log = true;
    settings.save(site.db()).await.unwrap();
    let client = site.client(Vec::new()).await;

    let response = client
        .get("/no-such-page/")
        .header(Header::new("Referer", "https://ref.test/start"))
        .header(Header::new("User-Agent", "MCTest/1.0"))
        .dispatch()
        .await;
    assert_eq!(response.status().code, 404);
    let logged = not_found::all(site.db()).await.unwrap();
    let row = logged
        .iter()
        .find(|r| r.url == "/no-such-page/")
        .expect("the 404 is logged");
    assert_eq!(row.referrer, "https://ref.test/start");
    assert_eq!(row.user_agent, "MCTest/1.0");

    // A visit with other headers replaces them; a visit with none keeps the last ones.
    client
        .get("/no-such-page/")
        .header(Header::new("Referer", "https://ref.test/two"))
        .header(Header::new("User-Agent", "MCTest/2.0"))
        .dispatch()
        .await;
    client.get("/no-such-page/").dispatch().await;
    let logged = not_found::all(site.db()).await.unwrap();
    let row = logged.iter().find(|r| r.url == "/no-such-page/").unwrap();
    assert_eq!(row.hits, 3);
    assert_eq!(row.referrer, "https://ref.test/two");
    assert_eq!(row.user_agent, "MCTest/2.0");
}
