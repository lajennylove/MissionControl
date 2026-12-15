//! SEOPress Insights (SEOPress PRO feature 22, task MC-T22). The keyword rank tracker: up to 50
//! keywords per site, checked daily in one of 52 Google locations against a rank provider's
//! endpoint, the position of the site kept per check, and the latest positions exported as CSV.
//! The provider is a fake server here. Insights needs no licence: every screen and every job runs
//! for everyone, and nothing in Mission Control is licence-gated (the owner's decision).

mod admin_support;
mod seo_support;

use std::sync::{Arc, Mutex};

use mission_control_core::hooks::{DEFAULT_PRIORITY, Hooks, Owner};
use mission_control_core::mail::MAIL_TRANSPORT;
use mission_control_core::seo::insights::{self, Settings};
use seo_support::{Site, fake_server};

const SECRET: &str = "test-only-site-secret";

/// A rank provider that ranks `example.test/page` second for "alpha" and not at all for "beta".
fn rank_provider() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    fake_server(|target| {
        if target.contains("q=alpha") {
            (
                200,
                r#"{"results":[{"url":"https://other.test/"},{"url":"https://example.test/page"}]}"#
                    .to_owned(),
            )
        } else {
            (
                200,
                r#"{"results":[{"url":"https://other.test/"}]}"#.to_owned(),
            )
        }
    })
}

fn settings_for(endpoint: String) -> Settings {
    Settings {
        domain: "example.test".to_owned(),
        location: "us".to_owned(),
        keywords: vec!["alpha".to_owned(), "beta".to_owned()],
        rank_endpoint: endpoint,
        ..Settings::default()
    }
}

#[rocket::async_test]
async fn a_daily_run_stores_each_keywords_position_and_the_csv_lists_it() {
    let site = Site::new().await;
    let db = site.db();
    let (base, seen) = rank_provider();
    insights::save_settings(db, &settings_for(format!("{base}/rank")))
        .await
        .unwrap();
    insights::save_key(db, "rank", "rank-key-1234", SECRET)
        .await
        .unwrap();

    let run = insights::run_daily(db, SECRET)
        .await
        .unwrap()
        .expect("the tracker is configured and unlocked");
    assert_eq!(run.checked, 2);
    assert_eq!(run.found, 1, "alpha is ranked, beta is not in the top 100");

    let requests = seen.lock().unwrap().clone();
    assert_eq!(requests.len(), 2, "one request per keyword");
    assert!(requests[0].contains("gl=us"), "{}", requests[0]);
    assert!(
        requests[0]
            .to_lowercase()
            .contains("authorization: bearer rank-key-1234"),
        "the key is sent as a bearer token: {}",
        requests[0]
    );

    let csv = insights::latest_csv(db, &settings_for(String::new()))
        .await
        .unwrap();
    assert!(
        csv.starts_with("keyword,location,position,url,checked_at\n"),
        "{csv}"
    );
    assert!(
        csv.contains("alpha,us,2,https://example.test/page,"),
        "{csv}"
    );
    assert!(csv.contains("beta,us,0,,"), "{csv}");
}

#[rocket::async_test]
async fn insights_runs_with_no_licence_at_all() {
    // No licence is saved anywhere in this site: the scheduled run and the manual run both work.
    let site = Site::new().await;
    let db = site.db();
    let (base, seen) = rank_provider();
    insights::save_settings(db, &settings_for(format!("{base}/rank")))
        .await
        .unwrap();
    insights::save_key(db, "rank", "rank-key-1234", SECRET)
        .await
        .unwrap();
    assert!(
        insights::run_daily(db, SECRET).await.unwrap().is_some(),
        "the scheduled run needs no licence"
    );
    assert!(
        insights::run_ranks(db, SECRET).await.is_ok(),
        "the manual run needs no licence"
    );
    assert_eq!(seen.lock().unwrap().len(), 4, "two keywords, two runs");
}

#[rocket::async_test]
async fn a_run_needs_a_domain_keywords_an_endpoint_and_a_key() {
    let site = Site::new().await;
    let db = site.db();
    assert!(
        insights::run_daily(db, SECRET).await.unwrap().is_none(),
        "nothing set"
    );
    let (base, _) = rank_provider();
    insights::save_settings(db, &settings_for(format!("{base}/rank")))
        .await
        .unwrap();
    assert!(
        insights::run_daily(db, SECRET).await.unwrap().is_none(),
        "no key saved yet"
    );
    insights::save_key(db, "rank", "rank-key-1234", SECRET)
        .await
        .unwrap();
    assert!(insights::run_daily(db, SECRET).await.unwrap().is_some());
}

#[rocket::async_test]
async fn the_provider_key_is_sealed_and_a_bad_answer_is_refused() {
    let site = Site::new().await;
    let db = site.db();
    insights::save_key(db, "rank", "rank-key-1234", SECRET)
        .await
        .unwrap();
    let stored = mission_control_core::content::get_option(db, &insights::key_option("rank"))
        .await
        .unwrap()
        .unwrap();
    let stored = stored.as_str().unwrap().to_owned();
    assert!(
        stored.starts_with("enc:v1:") && !stored.contains("rank-key-1234"),
        "{stored}"
    );
    assert_eq!(
        insights::read_key(db, "rank", SECRET).await.unwrap(),
        Some("rank-key-1234".to_owned())
    );
    assert!(
        insights::read_key(db, "rank", "other-secret")
            .await
            .is_err()
    );

    let (bad, _) = fake_server(|_| (200, "<html>no</html>".to_owned()));
    insights::save_settings(db, &settings_for(format!("{bad}/rank")))
        .await
        .unwrap();
    assert!(insights::run_ranks(db, SECRET).await.is_err());
    let (refused, _) = fake_server(|_| (500, r#"{"error":"quota"}"#.to_owned()));
    insights::save_settings(db, &settings_for(format!("{refused}/rank")))
        .await
        .unwrap();
    assert!(insights::run_ranks(db, SECRET).await.is_err());
}

#[test]
fn the_locations_are_52_and_a_keyword_list_is_at_most_50() {
    assert_eq!(insights::LOCATIONS.len(), 52);
    assert!(insights::location_name("us").is_some());
    assert!(insights::location_name("zz").is_none());
    let mut codes: Vec<&str> = insights::LOCATIONS.iter().map(|(code, _)| *code).collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), 52, "each location once");

    let fifty: String = (0..50).map(|i| format!("keyword {i}\n")).collect();
    assert_eq!(insights::parse_keywords(&fifty).unwrap().len(), 50);
    let fifty_one: String = (0..51).map(|i| format!("keyword {i}\n")).collect();
    assert!(insights::parse_keywords(&fifty_one).is_err());
    assert_eq!(
        insights::parse_keywords("  alpha \n\nalpha\nbeta\n").unwrap(),
        vec!["alpha".to_owned(), "beta".to_owned()],
        "trimmed, blank lines and repeats dropped"
    );
}

#[test]
fn a_position_is_the_first_result_on_the_domain_or_its_subdomains() {
    let urls: Vec<String> = [
        "https://other.test/",
        "https://notexample.test/",
        "https://blog.example.test/post",
        "https://www.example.test/page",
    ]
    .iter()
    .map(|u| (*u).to_owned())
    .collect();
    assert_eq!(insights::position_of("example.test", &urls), Some(3));
    assert_eq!(insights::position_of("missing.test", &urls), None);
    assert_eq!(
        insights::parse_results(r#"{"results":[{"url":"https://a.test/"}]}"#),
        Ok(vec!["https://a.test/".to_owned()])
    );
    assert!(insights::parse_results(r#"{"error":"x"}"#).is_err());
}

#[test]
fn the_insights_screen_works_without_a_licence_and_saves() {
    use admin_support::{choose_theme, get as admin_get, post, run, sign_in, token, user};
    use rocket::http::Status;

    run("seo_insights", |client, db| async move {
        let (_, admin) = user(&db, "insightsscreen", "administrator").await;
        sign_in(&client, &admin).await;
        for theme in ["ignite", "wordpress"] {
            choose_theme(&client, theme).await;
            let (status, html) = admin_get(&client, "/mc-admin/seo-insights/1/edit").await;
            assert_eq!(status, Status::Ok, "{theme}: {html}");
            for name in [
                "domain",
                "location",
                "keywords",
                "rank_endpoint",
                "rank_key",
                "report",
                "export",
                "competitors",
                "competitors_report",
                "backlinks_endpoint",
                "backlinks_key",
                "backlinks_run",
                "backlinks_report",
                "trends_endpoint",
                "trends_key",
                "trends_report",
                "alert_email",
                "slack_key",
            ] {
                assert!(
                    html.contains(&format!("data-ignite-field=\"{name}\"")),
                    "{theme}: {name}"
                );
            }
            assert!(
                !html.contains("features are locked"),
                "{theme}: no lock notice"
            );
        }
        let csrf = token(&client).await;
        let saved = post(
            &client,
            "/mc-admin/seo-insights/1",
            &[
                ("_token", &csrf),
                ("_method", "PUT"),
                ("domain", "example.test"),
            ],
        )
        .await;
        assert_eq!(
            saved.status(),
            Status::SeeOther,
            "the screen saves with no licence"
        );
    });
}

#[rocket::async_test]
async fn competitors_are_ranked_from_the_same_results() {
    let site = Site::new().await;
    let db = site.db();
    let (base, seen) = rank_provider();
    let mut settings = settings_for(format!("{base}/rank"));
    settings.competitors = vec!["other.test".to_owned(), "absent.test".to_owned()];
    insights::save_settings(db, &settings).await.unwrap();
    insights::save_key(db, "rank", "rank-key-1234", SECRET)
        .await
        .unwrap();
    insights::run_daily(db, SECRET)
        .await
        .unwrap()
        .expect("configured and unlocked");
    assert_eq!(
        seen.lock().unwrap().len(),
        2,
        "no extra requests for the competitors"
    );
    assert_eq!(
        insights::competitor_position(db, "other.test", "alpha", "us")
            .await
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        insights::competitor_position(db, "absent.test", "alpha", "us")
            .await
            .unwrap(),
        Some(0),
        "0 when the competitor is not in the top 100"
    );
}

#[rocket::async_test]
async fn backlinks_are_checked_weekly_with_their_own_key() {
    let site = Site::new().await;
    let db = site.db();
    let (base, seen) = fake_server(|_| {
        (
            200,
            r#"{"backlinks":120,"referring_domains":14}"#.to_owned(),
        )
    });
    let mut settings = settings_for(String::new());
    settings.backlinks_endpoint = format!("{base}/backlinks");
    insights::save_settings(db, &settings).await.unwrap();
    insights::save_key(db, "backlinks", "bl-key-5678", SECRET)
        .await
        .unwrap();
    let check = insights::run_weekly(db, SECRET)
        .await
        .unwrap()
        .expect("configured and unlocked");
    assert_eq!(
        check,
        insights::BacklinkCheck {
            backlinks: 120,
            referring_domains: 14
        }
    );
    let request = seen.lock().unwrap()[0].clone();
    assert!(request.contains("domain=example.test"), "{request}");
    assert!(
        request
            .to_lowercase()
            .contains("authorization: bearer bl-key-5678"),
        "{request}"
    );
    let history = insights::backlink_history(db, "example.test")
        .await
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!((history[0].0, history[0].1), (120, 14));
}

#[rocket::async_test]
async fn the_weekly_backlink_check_refuses_a_bad_answer() {
    let site = Site::new().await;
    let db = site.db();
    let (base, seen) = fake_server(|_| (200, r#"{"backlinks":1}"#.to_owned()));
    let mut settings = settings_for(String::new());
    settings.backlinks_endpoint = format!("{base}/backlinks");
    insights::save_settings(db, &settings).await.unwrap();
    insights::save_key(db, "backlinks", "bl-key-5678", SECRET)
        .await
        .unwrap();
    assert!(
        insights::run_weekly(db, SECRET).await.is_err(),
        "an answer without referring domains is refused"
    );
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "the check is sent with no licence"
    );
}

#[test]
fn competitors_are_domains_and_at_most_ten() {
    assert_eq!(
        insights::parse_domains("other.test\n\nexample.org\n").unwrap(),
        vec!["other.test".to_owned(), "example.org".to_owned()]
    );
    assert!(insights::parse_domains("https://other.test/").is_err());
    let eleven: String = (0..11).map(|i| format!("site{i}.test\n")).collect();
    assert!(insights::parse_domains(&eleven).is_err());
}

#[rocket::async_test]
async fn google_trends_are_read_per_keyword_with_their_key() {
    let site = Site::new().await;
    let db = site.db();
    let (base, seen) = fake_server(|_| {
        (
            200,
            r#"{"points":[{"date":"2026-11-01","value":40},{"date":"2026-11-08","value":55}]}"#
                .to_owned(),
        )
    });
    let mut settings = settings_for(String::new());
    settings.trends_endpoint = format!("{base}/trends");
    insights::save_settings(db, &settings).await.unwrap();
    insights::save_key(db, "trends", "tr-key-9999", SECRET)
        .await
        .unwrap();
    let stored = insights::run_trends_daily(db, SECRET)
        .await
        .unwrap()
        .expect("configured and unlocked");
    assert_eq!(stored, 2, "one series per keyword");
    assert_eq!(
        insights::latest_trend(db, "alpha", "us").await.unwrap(),
        Some(55)
    );
    let requests = seen.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[0].contains("q=alpha") && requests[0].contains("geo=us"),
        "{}",
        requests[0]
    );
    assert!(
        requests[0]
            .to_lowercase()
            .contains("authorization: bearer tr-key-9999"),
        "{}",
        requests[0]
    );
}

#[test]
fn a_trend_series_without_values_is_refused() {
    assert!(insights::parse_trends(r#"{"points":[{"date":"2026-11-01"}]}"#).is_err());
}

/// (to, subject, text) of each mail the fake transport accepted.
type Sent = Arc<Mutex<Vec<(String, String, String)>>>;

fn fake_transport() -> (Arc<Hooks>, Sent) {
    let hooks = Arc::new(Hooks::new());
    let sent: Sent = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&sent);
    hooks.add_filter(
        MAIL_TRANSPORT,
        DEFAULT_PRIORITY,
        Owner::Core,
        move |mut t| {
            seen.lock().unwrap().push((
                t.message.to.join(","),
                t.message.subject.clone(),
                t.message.text.clone().unwrap_or_default(),
            ));
            t.id = Some("mail-1".to_owned());
            t
        },
    );
    (hooks, sent)
}

#[rocket::async_test]
async fn a_drop_in_a_rank_is_reported_and_sent_by_mail_and_slack() {
    let site = Site::new().await;
    let db = site.db();
    let (base, _) = rank_provider();
    insights::save_settings(db, &settings_for(format!("{base}/rank")))
        .await
        .unwrap();
    insights::save_key(db, "rank", "rank-key-1234", SECRET)
        .await
        .unwrap();
    let first = insights::run_daily(db, SECRET).await.unwrap().unwrap();
    assert!(first.drops.is_empty(), "nothing to compare with yet");

    // The second check: alpha has fallen from second to ninth.
    let others: String = (0..8)
        .map(|i| format!(r#"{{"url":"https://other{i}.test/"}},"#))
        .collect();
    let fallen = format!(r#"{{"results":[{others}{{"url":"https://example.test/page"}}]}}"#);
    let (fallen_base, _) = fake_server(move |target| {
        if target.contains("q=alpha") {
            (200, fallen.clone())
        } else {
            (200, r#"{"results":[]}"#.to_owned())
        }
    });
    let mut settings = settings_for(format!("{fallen_base}/rank"));
    settings.alert_email = "ops@example.test".to_owned();
    insights::save_settings(db, &settings).await.unwrap();
    let second = insights::run_daily(db, SECRET).await.unwrap().unwrap();
    assert_eq!(second.drops.len(), 1, "{:?}", second.drops);
    assert!(
        second.drops[0].contains("alpha") && second.drops[0].contains("from 2 to 9"),
        "{:?}",
        second.drops
    );

    let (hooks, sent) = fake_transport();
    let (slack, slack_seen) = fake_server(|_| (200, "ok".to_owned()));
    insights::save_key(db, "slack", &format!("{slack}/hook"), SECRET)
        .await
        .unwrap();
    let outcome = insights::send_alerts(db, &hooks, SECRET, &second)
        .await
        .unwrap();
    assert_eq!(outcome, (true, true), "mailed and posted");
    let mails = sent.lock().unwrap().clone();
    assert_eq!(mails.len(), 1);
    assert_eq!(mails[0].0, "ops@example.test");
    assert!(mails[0].2.contains("alpha"), "{}", mails[0].2);
    let posts = slack_seen.lock().unwrap().clone();
    assert!(posts[0].starts_with("POST /hook"), "{}", posts[0]);

    assert_eq!(
        insights::send_alerts(db, &hooks, SECRET, &first)
            .await
            .unwrap(),
        (false, false),
        "no drop, nothing sent"
    );
    assert_eq!(sent.lock().unwrap().len(), 1);
}

#[rocket::async_test]
async fn an_alert_needs_a_recipient_or_a_webhook() {
    let site = Site::new().await;
    let db = site.db();
    let (hooks, sent) = fake_transport();
    let run = insights::RankRun {
        checked: 1,
        found: 0,
        drops: vec!["alpha dropped from 2 to 9".to_owned()],
    };
    assert_eq!(
        insights::send_alerts(db, &hooks, SECRET, &run)
            .await
            .unwrap(),
        (false, false)
    );
    assert!(sent.lock().unwrap().is_empty());
}
