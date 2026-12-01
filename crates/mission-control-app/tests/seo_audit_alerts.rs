//! SEO alerts, reading (b) (decided for Mission Control; see the status doc): a site audit
//! reports the problems it found that the previous scan did not, so a new problem shows at once.
//! Its own binary, on the plain site helper.

mod seo_support;

use mission_control_core::seo::audit;
use seo_support::Site;

#[rocket::async_test]
async fn a_scan_reports_the_problems_the_previous_scan_did_not_find() {
    let site = Site::new().await;
    let db = site.db();
    let alpha = site.post("post", "Alpha", "alpha", 1).await;
    let first = audit::scan(db).await.unwrap();
    // The first scan has no earlier scan to compare with.
    assert_eq!(audit::new_since_previous(db, first).await.unwrap(), None);

    // A new post with no meta description is a new problem; Alpha's problems were already there.
    let beta = site.post("post", "Beta", "beta", 2).await;
    let second = audit::scan(db).await.unwrap();
    let new = audit::new_since_previous(db, second)
        .await
        .unwrap()
        .expect("a previous scan exists");
    assert!(
        new.iter()
            .any(|f| f.post_id == beta.id && f.kind == "description_missing"),
        "{new:?}"
    );
    assert!(new.iter().all(|f| f.post_id != alpha.id), "{new:?}");

    // Nothing changed since the last scan: nothing is new.
    let third = audit::scan(db).await.unwrap();
    assert_eq!(
        audit::new_since_previous(db, third).await.unwrap(),
        Some(Vec::new())
    );
}
