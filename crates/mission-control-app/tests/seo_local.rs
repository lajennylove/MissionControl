//! Local SEO (SEOPress PRO feature 12, task MC-T17a): the business and its locations are saved on
//! SEO > Local SEO, in both admin themes, and feed the LocalBusiness schema: the front page prints
//! one schema per location, and a LocalBusiness schema of the editor can take a location by its
//! number.

mod admin_support;
mod seo_support;

use admin_support::{choose_theme, get as admin_get, post, run, sidebar, sign_in, token, user};
use mission_control_core::content::{get_option, set_option, set_post_meta};
use mission_control_core::seo::local::OPTION;
use rocket::http::Status;
use seo_support::{Site, get, head_of, json_ld};
use serde_json::{Value, json};

fn settings() -> Value {
    json!({
        "business_type": "Restaurant",
        "name": "Chez Nous",
        "logo": "https://example.test/logo.png",
        "same_as": "https://social.example/chez\nhttps://maps.example/chez",
        "locations": [
            {"name": "Chez Nous North", "telephone": "+1 555 0100", "street": "1 North St",
             "locality": "Springfield", "region": "IL", "postal_code": "62701", "country": "US",
             "latitude": "39.78", "longitude": "-89.65",
             "hours": [
                {"day": "Monday", "opens": "09:00", "closes": "17:00"},
                {"day": "Tuesday", "opens": "10:00"},
                {"day": "Funday", "opens": "10:00", "closes": "11:00"},
             ]},
            {"business_type": "CafeOrCoffeeShop", "street": "2 South St", "locality": "Shelbyville"},
        ],
    })
}

#[rocket::async_test]
async fn the_front_page_prints_a_local_business_schema_for_each_location() {
    let site = Site::new().await;
    site.post("post", "A post", "a-post", 1).await;
    set_option(site.db(), OPTION, &settings()).await.unwrap();
    let client = site.client(Vec::new()).await;

    let (status, body) = get(&client, "/").await;
    assert_eq!(status, Status::Ok);
    let schemas = json_ld(head_of(&body));
    assert_eq!(schemas.len(), 2, "{:?}", schemas);
    let north = &schemas[0];
    assert_eq!(north["@type"], "Restaurant");
    assert_eq!(north["name"], "Chez Nous North");
    assert_eq!(north["telephone"], "+1 555 0100");
    assert_eq!(north["address"]["streetAddress"], "1 North St");
    assert_eq!(north["address"]["addressCountry"], "US");
    assert_eq!(north["geo"]["latitude"], 39.78);
    assert_eq!(north["logo"], "https://example.test/logo.png");
    assert_eq!(north["sameAs"].as_array().unwrap().len(), 2);
    // Only the complete row with a real day is kept.
    let hours = north["openingHoursSpecification"].as_array().unwrap();
    assert_eq!(hours.len(), 1, "{north}");
    assert_eq!(hours[0]["dayOfWeek"], json!(["Monday"]));
    assert_eq!(hours[0]["opens"], "09:00");
    assert_eq!(hours[0]["closes"], "17:00");
    assert_eq!(north["@id"], "https://example.test/#local-business");
    // The second location has its own type and address, the shared name, and no empty fields.
    let south = &schemas[1];
    assert_eq!(south["@type"], "CafeOrCoffeeShop");
    assert_eq!(south["name"], "Chez Nous");
    assert_eq!(south["address"]["streetAddress"], "2 South St");
    assert!(south["address"].get("postalCode").is_none());
    assert!(south.get("telephone").is_none());
    assert!(south.get("openingHoursSpecification").is_none());
    assert_eq!(south["@id"], "https://example.test/#local-business-2");

    // Only the front page prints them; a post does not.
    let (_, post_page) = get(&client, "/a-post/").await;
    assert!(!post_page.contains("application/ld+json"));
    // Off for the front page.
    let mut off = settings();
    off["hide_on_front_page"] = json!(true);
    set_option(site.db(), OPTION, &off).await.unwrap();
    assert!(!get(&client, "/").await.1.contains("application/ld+json"));
}

#[rocket::async_test]
async fn a_local_business_schema_takes_a_location_by_its_number() {
    let site = Site::new().await;
    let post = site.post("page", "Contact", "contact", 1).await;
    set_option(site.db(), OPTION, &settings()).await.unwrap();
    set_post_meta(
        site.db(),
        post.id,
        "mc_seo_schemas",
        &json!([
            {"type": "local_business", "data": {"location": "2", "name": "The Cafe"}},
            {"type": "local_business", "data": {"name": "By hand", "street": "9 Hand St"}},
        ]),
    )
    .await
    .unwrap();
    let client = site.client(Vec::new()).await;
    let (_, body) = get(&client, "/contact/").await;
    let schemas = json_ld(head_of(&body));
    assert_eq!(schemas.len(), 2);
    // The block's own values win; the location fills the rest.
    assert_eq!(schemas[0]["name"], "The Cafe");
    assert_eq!(schemas[0]["@type"], "CafeOrCoffeeShop");
    assert_eq!(schemas[0]["address"]["streetAddress"], "2 South St");
    assert_eq!(schemas[0]["logo"], "https://example.test/logo.png");
    assert_eq!(schemas[1]["name"], "By hand");
    assert_eq!(schemas[1]["address"]["streetAddress"], "9 Hand St");
    // A number with no location writes nothing of its own.
    set_post_meta(
        site.db(),
        post.id,
        "mc_seo_schemas",
        &json!([{"type": "local_business", "data": {"location": "7"}}]),
    )
    .await
    .unwrap();
    let (_, body) = get(&client, "/contact/").await;
    // The site's title is the name of a business with nothing else to say.
    let schemas = json_ld(head_of(&body));
    assert_eq!(schemas[0]["name"], "Test Site");
}

/// The screen in both themes, and a save that feeds the front page.
#[test]
fn the_local_seo_screen_saves_and_feeds_the_schema() {
    run("seo_local", |client, db| async move {
        let (_, admin) = user(&db, "seoadmin4", "administrator").await;
        sign_in(&client, &admin).await;
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-local/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            assert!(html.contains("Local SEO"), "{theme}");
            for name in ["business_type", "name", "locations", "hide_on_front_page"] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
            assert!(
                sidebar(&html).contains("/mc-admin/seo-local"),
                "{theme}: the sidebar link"
            );
        }
        let csrf = token(&client).await;
        let response = post(
            &client,
            "/mc-admin/seo-local/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("business_type", "Store"),
                ("name", "Shop"),
                ("locations[0][_ignite_row]", "1"),
                ("locations[0][street]", "5 Main St"),
                ("locations[0][telephone]", "555"),
                ("locations[0][latitude]", "1.5"),
                ("locations[0][hours][0][_ignite_row]", "1"),
                ("locations[0][hours][0][day]", "Friday"),
                ("locations[0][hours][0][opens]", "08:00"),
                ("locations[0][hours][0][closes]", "12:00"),
            ],
        )
        .await;
        assert_eq!(response.status(), Status::SeeOther);
        let stored = get_option(&db, OPTION).await.unwrap().unwrap();
        assert_eq!(stored["business_type"], "Store");
        assert_eq!(stored["hide_on_front_page"], false);
        assert_eq!(stored["locations"][0]["street"], "5 Main St");
        assert_eq!(stored["locations"][0]["hours"][0]["day"], "Friday");
        // The edit form shows what was saved.
        let (_, html) = admin_get(&client, "/mc-admin/seo-local/1/edit").await;
        assert!(
            html.contains("5 Main St") && html.contains("value=\"Shop\""),
            "{html}"
        );
        // The front page prints it.
        let (status, front) = admin_get(&client, "/").await;
        assert_eq!(status, Status::Ok);
        let schemas = json_ld(head_of(&front));
        assert_eq!(schemas.len(), 1, "{}", head_of(&front));
        assert_eq!(schemas[0]["@type"], "Store");
        assert_eq!(schemas[0]["name"], "Shop");
        assert_eq!(schemas[0]["address"]["streetAddress"], "5 Main St");
        assert_eq!(
            schemas[0]["openingHoursSpecification"][0]["dayOfWeek"],
            json!(["Friday"])
        );
    });
}
