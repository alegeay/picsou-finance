//! CicController and CicSyncService over HTTP, the sidecar stubbed.

use picsou::ledger::sidecar::SidecarBank;
use picsou::testing::{Client, TestApp};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::support::{
    admin, answer, app_with_sidecar, balances, count, d, edit_account, fail, member, n,
    seed_account, session_of, settle,
};

const URL: &str = "CIC_AUTH_URL";
const BANK: SidecarBank = SidecarBank::Cic;
const LOGIN: &str = "12345678";

fn account(id: &str, kind: &str, balance: &str) -> Value {
    json!({ "externalId": id, "name": format!("Compte {id}"), "type": kind,
            "balanceEur": n(balance), "snapshotComplete": true })
}

fn listing(accounts: Vec<Value>, categories: &[&str]) -> Value {
    json!({ "accounts": accounts, "categoriesRead": categories })
}

async fn status(client: &Client) -> Value {
    client.get("/api/cic/status").send().await.json()
}

/// A typed login answered by a mobile confirmation, then the first import.
async fn login(sidecar: &MockServer, app: &TestApp, client: &Client) {
    answer(
        sidecar,
        "/initiate",
        json!({ "processId": "p-1", "mfaRequired": true, "mfaType": "APP_PUSH" }),
    )
    .await;
    answer(sidecar, "/complete", json!({ "sessionState": "state-1" })).await;
    let initiated = client
        .post("/api/cic/auth/initiate")
        .json(&json!({ "login": LOGIN, "password": "secret" }))
        .send()
        .await;
    assert_eq!(initiated.status, 200, "{}", initiated.text());
    assert_eq!(
        initiated.json(),
        json!({ "processId": "p-1", "mfaRequired": true, "mfaType": "APP_PUSH" })
    );
    let completed = client
        .post("/api/cic/auth/complete")
        .json(&json!({ "processId": "p-1" }))
        .send()
        .await;
    assert_eq!(completed.status, 200, "{}", completed.text());
    settle(app).await;
}

async fn insert_account(app: &TestApp, member_id: i64, id: &str, kind: &str, balance: &str) {
    picsou::db::query(
        "INSERT INTO account (member_id, name, type, provider, currency, current_balance, external_account_id, \
         is_manual, color) VALUES ($1, $2, $3::account_type, 'CIC', 'EUR', $4, $5, false, '#000')",
    )
    .bind(member_id)
    .bind(id)
    .bind(kind)
    .bind(d(balance))
    .bind(id)
    .execute(&app.state.db)
    .await
    .unwrap();
}

/// Stores a session with stored credentials, as a completed login leaves it.
async fn store_with_credentials(app: &TestApp, member_id: i64, plain_state: &str) {
    store_credentials(
        app,
        member_id,
        plain_state,
        json!({ "login": LOGIN, "password": "secret" }),
    )
    .await;
}

/// The same for a Crédit Mutuel login, or any other stored credentials.
async fn store_credentials(app: &TestApp, member_id: i64, plain_state: &str, credentials: Value) {
    let state = app.state.crypto.encrypt(plain_state).unwrap();
    let credentials = app.state.crypto.encrypt(&credentials.to_string()).unwrap();
    picsou::db::query(
        "INSERT INTO sidecar_session (bank, member_id, session_state, encrypted_credentials, last_validated_at, \
         is_active, sync_status) VALUES ('CIC', $1, $2, $3, now(), true, 'IDLE')",
    )
    .bind(member_id)
    .bind(state)
    .bind(credentials)
    .execute(&app.state.db)
    .await
    .unwrap();
}

#[tokio::test]
async fn status_without_a_session_is_inactive_and_cannot_reconnect() {
    let sidecar = MockServer::start().await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, _) = admin(&app).await;

    assert_eq!(
        status(&client).await,
        json!({ "isActive": false, "syncStatus": "IDLE", "canReconnect": false })
    );
}

#[tokio::test]
async fn a_confirmed_login_stores_the_credentials_and_imports_each_account_with_its_type() {
    let sidecar = MockServer::start().await;
    answer(
        &sidecar,
        "/accounts/listing",
        listing(
            vec![
                account("1001", "CHECKING", "1234.56"),
                account("cic_2002", "LIVRET_A", "5000.00"),
            ],
            &["CHECKING", "SAVINGS"],
        ),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;

    login(&sidecar, &app, &client).await;

    let session = session_of(&app, BANK, member_id).await.expect("session");
    let credentials = app
        .state
        .crypto
        .decrypt(session.encrypted_credentials.as_deref().unwrap())
        .unwrap();
    let parsed: Value = serde_json::from_str(&credentials).unwrap();
    assert_eq!(parsed, json!({ "login": LOGIN, "password": "secret" }));
    let current = status(&client).await;
    assert_eq!(current["syncStatus"], "SUCCESS");
    assert_eq!(current["canReconnect"], true);
    let rows: Vec<(String, String, String, Decimal, Option<Decimal>, bool)> = picsou::db::query_as(
        "SELECT external_account_id, type::text, color, current_balance, cash_balance, is_manual FROM account \
         ORDER BY external_account_id",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![
            (
                "cic_1001".into(),
                "CHECKING".into(),
                "#ec4899".into(),
                d("1234.56"),
                None,
                false
            ),
            (
                "cic_2002".into(),
                "LIVRET_A".into(),
                "#f59e0b".into(),
                d("5000.00"),
                None,
                false
            ),
        ]
    );
    assert_eq!(
        count(&app, "SELECT count(*) FROM balance_snapshot").await,
        2
    );
}

#[tokio::test]
async fn an_account_type_outside_current_and_savings_fails_the_import() {
    let sidecar = MockServer::start().await;
    answer(
        &sidecar,
        "/accounts/listing",
        listing(vec![account("1", "PEA", "10")], &["SAVINGS"]),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, _) = admin(&app).await;

    login(&sidecar, &app, &client).await;

    let current = status(&client).await;
    assert_eq!(current["syncStatus"], "FAILED");
    assert_eq!(current["lastSyncError"], "INVALID_DATA");
    assert_eq!(count(&app, "SELECT count(*) FROM account").await, 0);
}

#[tokio::test]
async fn every_invalid_listing_is_refused_whole() {
    let cases = [
        (
            json!({ "accounts": [], "categoriesRead": ["SAVINGS"] }),
            "PORTFOLIO_INCOMPLETE",
        ),
        (
            json!({ "categoriesRead": ["SAVINGS"] }),
            "PORTFOLIO_INCOMPLETE",
        ),
        (
            listing(
                vec![
                    json!({ "externalId": "1", "name": "A", "type": "CHECKING", "balanceEur": n("1"),
                             "snapshotComplete": false }),
                ],
                &["CHECKING"],
            ),
            "PORTFOLIO_INCOMPLETE",
        ),
        (
            listing(
                vec![
                    account("1", "CHECKING", "1"),
                    account("cic_1", "CHECKING", "2"),
                ],
                &["CHECKING"],
            ),
            "INVALID_DATA",
        ),
        (
            listing(
                vec![
                    json!({ "externalId": " ", "type": "CHECKING", "balanceEur": n("1"),
                                 "snapshotComplete": true }),
                ],
                &[],
            ),
            "INVALID_DATA",
        ),
        (
            listing(
                vec![json!({ "externalId": "1", "type": "CHECKING", "snapshotComplete": true })],
                &[],
            ),
            "INVALID_DATA",
        ),
        (
            listing(
                vec![
                    json!({ "externalId": "1", "type": "NOT_A_TYPE", "balanceEur": n("1"),
                                 "snapshotComplete": true }),
                ],
                &[],
            ),
            "INVALID_DATA",
        ),
        (json!({ "accounts": [null] }), "INTERNAL_ERROR"),
    ];
    for (body, code) in cases {
        let sidecar = MockServer::start().await;
        answer(&sidecar, "/accounts/listing", body.clone()).await;
        let app = app_with_sidecar(URL, &sidecar).await;
        let (client, member_id) = admin(&app).await;
        insert_account(&app, member_id, "cic_old", "CHECKING", "42").await;

        login(&sidecar, &app, &client).await;

        let current = status(&client).await;
        assert_eq!(current["lastSyncError"], code, "{body}");
        assert_eq!(
            balances(&app).await,
            vec![("cic_old".into(), d("42"))],
            "{body}"
        );
    }
}

#[tokio::test]
async fn an_older_sidecar_without_the_listing_route_is_read_from_its_bare_list() {
    let sidecar = MockServer::start().await;
    fail(
        &sidecar,
        "/accounts/listing",
        404,
        json!({ "detail": "Not Found" }),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/accounts"))
        .and(body_partial_json(json!({ "sessionState": "state-1" })))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([account("1", "LIVRET_A", "10")])),
        )
        .expect(1)
        .mount(&sidecar)
        .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    // No tables reported: the categories of the returned accounts decide what may close.
    insert_account(&app, member_id, "cic_gone", "LDDS", "20").await;
    insert_account(&app, member_id, "cic_checking", "CHECKING", "30").await;

    login(&sidecar, &app, &client).await;

    assert_eq!(status(&client).await["syncStatus"], "SUCCESS");
    assert_eq!(
        balances(&app).await,
        vec![
            ("cic_1".into(), d("10")),
            ("cic_checking".into(), d("30")),
            ("cic_gone".into(), d("0")),
        ]
    );
}

#[tokio::test]
async fn another_error_status_of_the_listing_does_not_fall_back() {
    let sidecar = MockServer::start().await;
    fail(&sidecar, "/accounts/listing", 503, json!({})).await;
    Mock::given(method("POST"))
        .and(path("/accounts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(0)
        .mount(&sidecar)
        .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, _) = admin(&app).await;

    login(&sidecar, &app, &client).await;

    assert_eq!(
        status(&client).await["lastSyncError"],
        "UPSTREAM_UNAVAILABLE"
    );
}

#[tokio::test]
async fn an_unlisted_account_closes_at_zero_only_when_its_table_was_read() {
    let sidecar = MockServer::start().await;
    // The savings table was read and is empty; the current-account table is missing.
    answer(
        &sidecar,
        "/accounts/listing",
        listing(vec![account("1", "CHECKING", "10")], &["SAVINGS"]),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    insert_account(&app, member_id, "cic_livret", "LIVRET_A", "500").await;
    insert_account(&app, member_id, "cic_other_checking", "CHECKING", "70").await;
    insert_account(&app, member_id, "cic_zero", "LEP", "0").await;
    insert_account(&app, member_id, "foreign", "SAVINGS", "9").await;

    login(&sidecar, &app, &client).await;

    assert_eq!(status(&client).await["syncStatus"], "SUCCESS");
    assert_eq!(
        balances(&app).await,
        vec![
            ("cic_1".into(), d("10")),
            ("cic_livret".into(), d("0")),
            ("cic_other_checking".into(), d("70")),
            ("cic_zero".into(), d("0")),
            ("foreign".into(), d("9")),
        ]
    );
    let closed_snapshot: Decimal = picsou::db::query_scalar(
        "SELECT s.balance FROM balance_snapshot s JOIN account a ON a.id = s.account_id \
         WHERE a.external_account_id = 'cic_livret'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(closed_snapshot, Decimal::ZERO);
    assert_eq!(
        count(&app, "SELECT count(*) FROM balance_snapshot").await,
        2,
        "the zero balance already closed is left alone"
    );
}

#[tokio::test]
async fn a_soft_deleted_account_is_not_resurrected() {
    let sidecar = MockServer::start().await;
    answer(
        &sidecar,
        "/accounts/listing",
        listing(vec![account("1", "CHECKING", "10")], &["CHECKING"]),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    insert_account(&app, member_id, "cic_1", "CHECKING", "5").await;
    picsou::db::query("UPDATE account SET deleted_at = now()")
        .execute(&app.state.db)
        .await
        .unwrap();

    login(&sidecar, &app, &client).await;

    assert_eq!(status(&client).await["syncStatus"], "SUCCESS");
    assert_eq!(balances(&app).await, vec![("cic_1".into(), d("5"))]);
}

#[tokio::test]
async fn an_expired_session_logs_in_again_with_the_stored_credentials_and_the_previous_session() {
    let sidecar = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/accounts/listing"))
        .and(body_partial_json(json!({ "sessionState": "state-1" })))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({ "detail": "SESSION_EXPIRED" })),
        )
        .mount(&sidecar)
        .await;
    Mock::given(method("POST"))
        .and(path("/accounts/listing"))
        .and(body_partial_json(json!({ "sessionState": "state-2" })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(listing(vec![account("1", "CHECKING", "10")], &["CHECKING"])),
        )
        .mount(&sidecar)
        .await;
    Mock::given(method("POST"))
        .and(path("/initiate"))
        .and(body_partial_json(json!({
            "unattended": true, "login": LOGIN, "password": "secret", "sessionState": "state-1"
        })))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "mfaRequired": false, "sessionState": "state-2" })),
        )
        .expect(1)
        .mount(&sidecar)
        .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    store_with_credentials(&app, member_id, "state-1").await;

    let queued = client.post("/api/cic/sync").send().await;
    assert_eq!(queued.status, 202, "{}", queued.text());
    assert_eq!(queued.json()["syncStatus"], "QUEUED");
    settle(&app).await;

    assert_eq!(status(&client).await["syncStatus"], "SUCCESS");
    let session = session_of(&app, BANK, member_id).await.unwrap();
    assert_eq!(
        app.state.crypto.decrypt(&session.session_state).unwrap(),
        "state-2"
    );
}

#[tokio::test]
async fn a_re_login_that_asks_for_a_new_confirmation_asks_the_saver_to_reconnect() {
    let sidecar = MockServer::start().await;
    fail(
        &sidecar,
        "/accounts/listing",
        401,
        json!({ "detail": "SESSION_EXPIRED" }),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/initiate"))
        .and(body_partial_json(json!({ "unattended": true })))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "mfaRequired": true, "processId": "p-2", "mfaType": "APP_PUSH" }),
        ))
        .mount(&sidecar)
        .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    store_with_credentials(&app, member_id, "state-1").await;

    client.post("/api/cic/sync").send().await;
    settle(&app).await;

    let current = status(&client).await;
    assert_eq!(current["isActive"], false);
    assert_eq!(current["lastSyncError"], "SESSION_EXPIRED");
    assert_eq!(
        current["canReconnect"], true,
        "the saver can reconnect from the stored login"
    );
}

#[tokio::test]
async fn an_expired_session_without_stored_credentials_does_not_try_to_log_in() {
    let sidecar = MockServer::start().await;
    fail(
        &sidecar,
        "/accounts/listing",
        401,
        json!({ "detail": "SESSION_EXPIRED" }),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/initiate"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(0)
        .mount(&sidecar)
        .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    super::support::store_session(&app, BANK, member_id, "state-1").await;

    client.post("/api/cic/sync").send().await;
    settle(&app).await;

    assert_eq!(status(&client).await["lastSyncError"], "SESSION_EXPIRED");
}

#[tokio::test]
async fn a_rejected_stored_password_is_forgotten_so_it_is_not_replayed_daily() {
    let sidecar = MockServer::start().await;
    fail(
        &sidecar,
        "/accounts/listing",
        401,
        json!({ "detail": "INVALID_CREDENTIALS" }),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    store_with_credentials(&app, member_id, "state-1").await;

    client.post("/api/cic/sync").send().await;
    settle(&app).await;

    let session = session_of(&app, BANK, member_id).await.unwrap();
    assert!(session.encrypted_credentials.is_none());
    assert!(!session.active);
    assert_eq!(status(&client).await["canReconnect"], false);
}

#[tokio::test]
async fn a_first_login_sends_no_previous_session_and_a_later_one_replays_it() {
    let sidecar = MockServer::start().await;
    answer(
        &sidecar,
        "/initiate",
        json!({ "processId": "p-1", "mfaRequired": true, "mfaType": "SMS" }),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    let body = json!({ "login": LOGIN, "password": "secret" });

    client
        .post("/api/cic/auth/initiate")
        .json(&body)
        .send()
        .await;
    super::support::store_session(&app, BANK, member_id, "{\"cookies\":[]}").await;
    client
        .post("/api/cic/auth/initiate")
        .json(&body)
        .send()
        .await;

    let requests = sidecar.received_requests().await.unwrap();
    let bodies: Vec<Value> = requests.iter().map(|r| r.body_json().unwrap()).collect();
    assert_eq!(bodies[0], json!({ "login": LOGIN, "password": "secret" }));
    assert_eq!(
        bodies[1],
        json!({ "login": LOGIN, "password": "secret", "sessionState": "{\"cookies\":[]}" })
    );
}

#[tokio::test]
async fn a_login_the_device_is_remembered_for_stores_the_session_at_once() {
    let sidecar = MockServer::start().await;
    answer(
        &sidecar,
        "/initiate",
        json!({ "processId": null, "mfaRequired": false, "mfaType": null, "sessionState": "s" }),
    )
    .await;
    answer(
        &sidecar,
        "/accounts/listing",
        listing(vec![account("1", "CHECKING", "10")], &["CHECKING"]),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, _) = admin(&app).await;

    let response = client
        .post("/api/cic/auth/initiate")
        .json(&json!({ "login": LOGIN, "password": "secret" }))
        .send()
        .await;
    settle(&app).await;

    assert_eq!(response.json(), json!({ "mfaRequired": false }));
    let current = status(&client).await;
    assert_eq!(current["syncStatus"], "SUCCESS");
    assert_eq!(current["canReconnect"], true);
}

#[tokio::test]
async fn a_reconnection_uses_the_stored_credentials_and_the_previous_session() {
    let sidecar = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/initiate"))
        .and(body_partial_json(
            json!({ "login": LOGIN, "password": "secret", "sessionState": "state-1" }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({ "processId": "p1", "mfaRequired": true, "mfaType": "APP_PUSH" }),
        ))
        .expect(1)
        .mount(&sidecar)
        .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    store_with_credentials(&app, member_id, "state-1").await;

    let response = client.post("/api/cic/auth/reconnect").send().await;

    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(
        response.json(),
        json!({ "processId": "p1", "mfaRequired": true, "mfaType": "APP_PUSH" })
    );
    let sent: Value = sidecar.received_requests().await.unwrap()[0]
        .body_json()
        .unwrap();
    assert!(
        sent.get("unattended").is_none(),
        "the saver is there to approve"
    );
}

#[tokio::test]
async fn a_reconnection_without_stored_credentials_asks_the_saver_to_type_them() {
    let sidecar = MockServer::start().await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;

    let none = client.post("/api/cic/auth/reconnect").send().await;
    super::support::store_session(&app, BANK, member_id, "state-1").await;
    let without = client.post("/api/cic/auth/reconnect").send().await;
    picsou::db::query("UPDATE sidecar_session SET encrypted_credentials = 'garbage'")
        .execute(&app.state.db)
        .await
        .unwrap();
    let unreadable = client.post("/api/cic/auth/reconnect").send().await;

    for (response, detail) in [
        (none, "No stored CIC credentials"),
        (without, "No stored CIC credentials"),
        (unreadable, "Stored CIC credentials are unreadable"),
    ] {
        assert_eq!(response.status, 422);
        assert_eq!(response.json()["code"], "SESSION_EXPIRED");
        assert_eq!(response.json()["detail"], detail);
    }
    assert!(sidecar.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_password_rejected_during_a_reconnection_requires_new_credentials() {
    for active in [true, false] {
        let sidecar = MockServer::start().await;
        fail(
            &sidecar,
            "/initiate",
            401,
            json!({ "detail": "INVALID_CREDENTIALS" }),
        )
        .await;
        let app = app_with_sidecar(URL, &sidecar).await;
        let (client, member_id) = admin(&app).await;
        store_with_credentials(&app, member_id, "state-1").await;
        if !active {
            picsou::db::query(
                "UPDATE sidecar_session SET is_active = false, sync_status = 'FAILED', \
                 last_sync_error = 'SESSION_EXPIRED'",
            )
            .execute(&app.state.db)
            .await
            .unwrap();
        }

        let rejected = client.post("/api/cic/auth/reconnect").send().await;

        assert_eq!(rejected.json()["code"], "INVALID_CREDENTIALS");
        assert_eq!(
            rejected.json()["detail"],
            "CIC rejected the customer number or password"
        );
        let current = status(&client).await;
        assert_eq!(current["isActive"], false);
        assert_eq!(current["canReconnect"], false);
        assert_eq!(current["syncStatus"], "FAILED");
        assert_eq!(current["lastSyncError"], "INVALID_CREDENTIALS");
        let again = client.post("/api/cic/auth/reconnect").send().await;
        assert_eq!(again.json()["code"], "SESSION_EXPIRED");
        assert_eq!(sidecar.received_requests().await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn a_transient_reconnection_failure_keeps_the_stored_credentials() {
    let sidecar = MockServer::start().await;
    fail(&sidecar, "/initiate", 503, json!({})).await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    store_with_credentials(&app, member_id, "state-1").await;

    let response = client.post("/api/cic/auth/reconnect").send().await;

    assert_eq!(response.json()["code"], "UPSTREAM_UNAVAILABLE");
    let current = status(&client).await;
    assert_eq!(current["canReconnect"], true);
    assert_eq!(current["isActive"], true);
}

#[tokio::test]
async fn a_mistyped_sms_code_keeps_the_attempt_for_the_next_try() {
    let sidecar = MockServer::start().await;
    answer(
        &sidecar,
        "/initiate",
        json!({ "processId": "p4", "mfaRequired": true, "mfaType": "SMS" }),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/complete"))
        .and(body_partial_json(
            json!({ "processId": "p4", "code": "000000" }),
        ))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({ "detail": "INVALID_OTP" })))
        .mount(&sidecar)
        .await;
    Mock::given(method("POST"))
        .and(path("/complete"))
        .and(body_partial_json(
            json!({ "processId": "p4", "code": "123456" }),
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "sessionState": "cookies" })),
        )
        .mount(&sidecar)
        .await;
    fail(&sidecar, "/accounts/listing", 503, json!({})).await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    client
        .post("/api/cic/auth/initiate")
        .json(&json!({ "login": LOGIN, "password": "secret" }))
        .send()
        .await;

    let wrong = client
        .post("/api/cic/auth/complete")
        .json(&json!({ "processId": "p4", "code": "000000" }))
        .send()
        .await;
    assert_eq!(wrong.json()["code"], "INVALID_OTP");
    assert_eq!(wrong.json()["detail"], "CIC rejected the SMS code");
    assert!(session_of(&app, BANK, member_id).await.is_none());
    let right = client
        .post("/api/cic/auth/complete")
        .json(&json!({ "processId": "p4", "code": "123456" }))
        .send()
        .await;
    settle(&app).await;

    assert_eq!(right.status, 200, "{}", right.text());
    assert_eq!(right.json()["canReconnect"], true);
    let session = session_of(&app, BANK, member_id).await.unwrap();
    assert!(session.encrypted_credentials.is_some());
    let replay = client
        .post("/api/cic/auth/complete")
        .json(&json!({ "processId": "p4", "code": "123456" }))
        .send()
        .await;
    assert_eq!(
        replay.json()["code"],
        "AUTH_ATTEMPT_EXPIRED",
        "an attempt completes only once"
    );
}

#[tokio::test]
async fn completing_an_unknown_foreign_cleared_or_expired_attempt_never_reaches_the_sidecar() {
    let sidecar = MockServer::start().await;
    answer(
        &sidecar,
        "/initiate",
        json!({ "processId": "p-1", "mfaRequired": true, "mfaType": "APP_PUSH" }),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/complete"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "sessionState": "s" })))
        .expect(0)
        .mount(&sidecar)
        .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    let (other, _) = member(&app, "bob").await;
    let initiate = || async {
        client
            .post("/api/cic/auth/initiate")
            .json(&json!({ "login": LOGIN, "password": "secret" }))
            .send()
            .await;
    };
    let complete = |who: &Client, process_id: &str| {
        who.post("/api/cic/auth/complete")
            .json(&json!({ "processId": process_id }))
            .send()
    };

    initiate().await;
    let foreign = complete(&other, "p-1").await;
    let unknown = complete(&client, "nope").await;
    other.delete("/api/cic/session").send().await;
    client.delete("/api/cic/session").send().await;
    let cleared = complete(&client, "p-1").await;
    initiate().await;
    app.clock.advance(std::time::Duration::from_secs(600));
    let expired = complete(&client, "p-1").await;

    for response in [foreign, unknown, cleared, expired] {
        assert_eq!(response.status, 422);
        assert_eq!(response.json()["code"], "AUTH_ATTEMPT_EXPIRED");
        assert_eq!(
            response.json()["detail"],
            "CIC authentication attempt expired"
        );
    }
    assert!(session_of(&app, BANK, member_id).await.is_none());
}

#[tokio::test]
async fn sync_without_a_session_or_with_an_expired_one_asks_to_reconnect() {
    let sidecar = MockServer::start().await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;

    let none = client.post("/api/cic/sync").send().await;
    store_with_credentials(&app, member_id, "s").await;
    picsou::db::query("UPDATE sidecar_session SET is_active = false")
        .execute(&app.state.db)
        .await
        .unwrap();
    let expired = client.post("/api/cic/sync").send().await;

    assert_eq!(none.status, 422);
    assert_eq!(none.json()["code"], "SESSION_EXPIRED");
    assert_eq!(
        none.json()["detail"],
        "No active CIC session. Please reconnect."
    );
    assert_eq!(
        expired.json()["detail"],
        "The CIC session expired. Please reconnect."
    );
}

#[tokio::test]
async fn status_reconnect_and_clear_use_only_the_current_member() {
    let sidecar = MockServer::start().await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    let (other, _) = member(&app, "bob").await;
    store_with_credentials(&app, member_id, "s").await;

    assert_eq!(status(&other).await["canReconnect"], false);
    assert_eq!(
        other.post("/api/cic/auth/reconnect").send().await.json()["code"],
        "SESSION_EXPIRED"
    );
    assert_eq!(other.delete("/api/cic/session").send().await.status, 204);
    assert_eq!(status(&client).await["canReconnect"], true);
    assert_eq!(client.delete("/api/cic/session").send().await.status, 204);
    assert!(session_of(&app, BANK, member_id).await.is_none());
}

#[tokio::test]
async fn the_scheduled_resync_asks_for_reauthentication_once_the_session_is_gone() {
    let sidecar = MockServer::start().await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (_, member_id) = admin(&app).await;
    store_with_credentials(&app, member_id, "s").await;
    picsou::db::query(
        "UPDATE sidecar_session SET is_active = false, sync_status = 'FAILED', last_sync_error = 'SESSION_EXPIRED'",
    )
    .execute(&app.state.db)
    .await
    .unwrap();

    let result = picsou::connectors::cic::resync_reporting(&app.state, member_id).await;

    assert_eq!(
        result.status,
        picsou::ledger::sidecar::SyncStatus::NeedsReauth
    );
}

#[tokio::test]
async fn validation_and_the_three_budgets() {
    let sidecar = MockServer::start().await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, _) = admin(&app).await;

    let bad_code = client
        .post("/api/cic/auth/complete")
        .json(&json!({ "processId": "p", "code": "12a4" }))
        .send()
        .await;
    assert_eq!(bad_code.status, 422);
    assert_eq!(bad_code.json()["errors"]["code"], r#"must match "\d{4,8}""#);
    let bad_login = client
        .post("/api/cic/auth/initiate")
        .json(&json!({ "login": "x".repeat(101), "password": " " }))
        .send()
        .await;
    assert_eq!(bad_login.status, 422);
    assert_eq!(
        bad_login.json()["errors"]["login"],
        "size must be between 0 and 100"
    );
    assert_eq!(bad_login.json()["errors"]["password"], "must not be blank");

    // Initiate and reconnect share the five-attempt budget; validation spends none of it.
    for attempt in 0..5 {
        let response = if attempt % 2 == 0 {
            client
                .post("/api/cic/auth/initiate")
                .json(&json!({ "login": LOGIN, "password": "secret" }))
                .send()
                .await
        } else {
            client.post("/api/cic/auth/reconnect").send().await
        };
        assert_eq!(response.status, 422, "attempt {attempt}");
    }
    let initiate = client
        .post("/api/cic/auth/initiate")
        .json(&json!({ "login": LOGIN, "password": "secret" }))
        .send()
        .await;
    let reconnect = client.post("/api/cic/auth/reconnect").send().await;
    for response in [initiate, reconnect] {
        assert_eq!(response.status, 429);
        assert_eq!(
            response.json()["detail"],
            "Too many CIC authentication attempts. Please wait before retrying."
        );
    }
    for _ in 0..10 {
        let response = client
            .post("/api/cic/auth/complete")
            .json(&json!({ "processId": "p" }))
            .send()
            .await;
        assert_eq!(response.status, 422);
    }
    let limited = client
        .post("/api/cic/auth/complete")
        .json(&json!({ "processId": "p" }))
        .send()
        .await;
    assert_eq!(limited.status, 429);
    assert_eq!(
        client.post("/api/cic/sync").send().await.status,
        422,
        "the sync budget is separate"
    );
}

#[tokio::test]
async fn startup_recovery_fails_in_flight_syncs() {
    let sidecar = MockServer::start().await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    store_with_credentials(&app, member_id, "s").await;
    picsou::db::query("UPDATE sidecar_session SET sync_status = 'RUNNING'")
        .execute(&app.state.db)
        .await
        .unwrap();

    let recovered = picsou::connectors::cic::recover_interrupted_syncs(&app.state)
        .await
        .unwrap();

    assert_eq!(recovered, 1);
    let current = status(&client).await;
    assert_eq!(current["syncStatus"], "FAILED");
    assert_eq!(current["lastSyncError"], "INTERNAL_ERROR");
}

const CREDIT_MUTUEL: &str = "CREDIT_MUTUEL";

/// A sidecar route that only answers a body naming Crédit Mutuel, and must be called once.
async fn answer_credit_mutuel(sidecar: &MockServer, route: &str, also: Value, body: Value) {
    Mock::given(method("POST"))
        .and(path(route))
        .and(body_partial_json(json!({ "bank": CREDIT_MUTUEL })))
        .and(body_partial_json(also))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .expect(1)
        .mount(sidecar)
        .await;
}

async fn providers(app: &TestApp) -> Vec<(String, String)> {
    picsou::db::query_as(
        "SELECT external_account_id, provider FROM account ORDER BY external_account_id",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap()
}

async fn stored_credentials(app: &TestApp, member_id: i64) -> Value {
    let session = session_of(app, BANK, member_id).await.expect("session");
    let plain = app
        .state
        .crypto
        .decrypt(&session.encrypted_credentials.expect("credentials"))
        .unwrap();
    serde_json::from_str(&plain).unwrap()
}

#[tokio::test]
async fn a_credit_mutuel_login_names_its_site_to_the_sidecar_and_its_accounts_after_it() {
    let sidecar = MockServer::start().await;
    answer_credit_mutuel(
        &sidecar,
        "/initiate",
        json!({ "login": LOGIN, "password": "secret" }),
        json!({ "processId": "p-1", "mfaRequired": true, "mfaType": "APP_PUSH" }),
    )
    .await;
    answer_credit_mutuel(
        &sidecar,
        "/complete",
        json!({ "processId": "p-1" }),
        json!({ "sessionState": "state-1" }),
    )
    .await;
    answer_credit_mutuel(
        &sidecar,
        "/accounts/listing",
        json!({ "sessionState": "state-1" }),
        listing(
            vec![
                account("1001", "CHECKING", "1234.56"),
                account("2002", "LIVRET_A", "5000.00"),
            ],
            &["CHECKING", "SAVINGS"],
        ),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;

    let initiated = client
        .post("/api/cic/auth/initiate")
        .json(&json!({ "login": LOGIN, "password": "secret", "bank": CREDIT_MUTUEL }))
        .send()
        .await;
    assert_eq!(initiated.status, 200, "{}", initiated.text());
    let completed = client
        .post("/api/cic/auth/complete")
        .json(&json!({ "processId": "p-1" }))
        .send()
        .await;
    assert_eq!(completed.status, 200, "{}", completed.text());
    settle(&app).await;

    assert_eq!(status(&client).await["syncStatus"], "SUCCESS");
    assert_eq!(
        providers(&app).await,
        vec![
            ("cic_1001".into(), "Crédit Mutuel".into()),
            ("cic_2002".into(), "Crédit Mutuel".into()),
        ]
    );
    assert_eq!(
        stored_credentials(&app, member_id).await,
        json!({ "login": LOGIN, "password": "secret", "bank": CREDIT_MUTUEL })
    );
}

/// The Python sidecar refuses a field it does not know, and a session stored before Crédit
/// Mutuel has no site: a CIC login stays exactly what it was.
#[tokio::test]
async fn a_cic_login_neither_sends_nor_stores_a_site() {
    let sidecar = MockServer::start().await;
    answer(
        &sidecar,
        "/accounts/listing",
        listing(vec![account("1", "CHECKING", "5")], &["CHECKING"]),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;

    login(&sidecar, &app, &client).await;

    assert_eq!(status(&client).await["syncStatus"], "SUCCESS");
    for request in sidecar.received_requests().await.expect("recorded") {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert!(body.get("bank").is_none(), "{}", request.url.path());
    }
    assert_eq!(
        stored_credentials(&app, member_id).await,
        json!({ "login": LOGIN, "password": "secret" })
    );
}

#[tokio::test]
async fn an_expired_credit_mutuel_session_logs_in_again_at_credit_mutuel() {
    let sidecar = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/accounts/listing"))
        .and(body_partial_json(
            json!({ "sessionState": "state-1", "bank": CREDIT_MUTUEL }),
        ))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({ "detail": "SESSION_EXPIRED" })),
        )
        .expect(1)
        .mount(&sidecar)
        .await;
    answer_credit_mutuel(
        &sidecar,
        "/initiate",
        json!({ "unattended": true, "login": LOGIN, "password": "secret", "sessionState": "state-1" }),
        json!({ "mfaRequired": false, "sessionState": "state-2" }),
    )
    .await;
    answer_credit_mutuel(
        &sidecar,
        "/accounts/listing",
        json!({ "sessionState": "state-2" }),
        listing(vec![account("1", "LIVRET_A", "10")], &["SAVINGS"]),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    store_credentials(
        &app,
        member_id,
        "state-1",
        json!({ "login": LOGIN, "password": "secret", "bank": CREDIT_MUTUEL }),
    )
    .await;

    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;

    assert_eq!(status(&client).await["syncStatus"], "SUCCESS");
}

#[tokio::test]
async fn a_reconnection_goes_to_the_site_of_the_stored_credentials() {
    let sidecar = MockServer::start().await;
    answer_credit_mutuel(
        &sidecar,
        "/initiate",
        json!({ "login": LOGIN, "password": "secret", "sessionState": "state-1" }),
        json!({ "processId": "p-1", "mfaRequired": true, "mfaType": "APP_PUSH" }),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    store_credentials(
        &app,
        member_id,
        "state-1",
        json!({ "login": LOGIN, "password": "secret", "bank": CREDIT_MUTUEL }),
    )
    .await;

    let reconnected = client.post("/api/cic/auth/reconnect").send().await;

    assert_eq!(reconnected.status, 200, "{}", reconnected.text());
}

/// Its cookies mean nothing at the other site, and they are not the other site's to see.
#[tokio::test]
async fn a_login_at_the_other_site_does_not_replay_the_stored_session() {
    let sidecar = MockServer::start().await;
    answer(
        &sidecar,
        "/initiate",
        json!({ "processId": "p-1", "mfaRequired": true, "mfaType": "APP_PUSH" }),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    store_with_credentials(&app, member_id, "state-1").await;

    let initiated = client
        .post("/api/cic/auth/initiate")
        .json(&json!({ "login": LOGIN, "password": "secret", "bank": CREDIT_MUTUEL }))
        .send()
        .await;

    assert_eq!(initiated.status, 200, "{}", initiated.text());
    let requests = sidecar.received_requests().await.expect("recorded");
    let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(
        body,
        json!({ "login": LOGIN, "password": "secret", "bank": CREDIT_MUTUEL })
    );
}

#[tokio::test]
async fn credentials_stored_for_an_unknown_site_are_never_sent_to_a_bank() {
    let sidecar = MockServer::start().await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    store_credentials(
        &app,
        member_id,
        "state-1",
        json!({ "login": LOGIN, "password": "secret", "bank": "ELSEWHERE" }),
    )
    .await;

    let reconnected = client.post("/api/cic/auth/reconnect").send().await;

    assert_eq!(reconnected.status, 422, "{}", reconnected.text());
    assert_eq!(reconnected.json()["code"], "SESSION_EXPIRED");
    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;
    assert_eq!(status(&client).await["lastSyncError"], "SESSION_EXPIRED");
    assert!(sidecar.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_credit_mutuel_connection_is_named_after_its_bank() {
    let sidecar = MockServer::start().await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    insert_account(&app, member_id, "cic_1", "LIVRET_A", "50").await;
    picsou::db::query("UPDATE account SET provider = 'Crédit Mutuel'")
        .execute(&app.state.db)
        .await
        .unwrap();
    let id: i64 = picsou::db::query_scalar("SELECT id FROM account")
        .fetch_one(&app.state.db)
        .await
        .unwrap();

    let impact = client
        .get(&format!("/api/accounts/{id}/deletion-impact"))
        .send()
        .await;

    assert_eq!(
        impact.json(),
        json!({ "removesConnection": true, "connectionLabel": "Crédit Mutuel" })
    );
}

#[tokio::test]
async fn an_unknown_site_is_refused_before_the_login_budget_and_the_sidecar() {
    let sidecar = MockServer::start().await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, _) = admin(&app).await;

    for bank in ["credit_mutuel", "Crédit Mutuel", ""] {
        let refused = client
            .post("/api/cic/auth/initiate")
            .json(&json!({ "login": LOGIN, "password": "secret", "bank": bank }))
            .send()
            .await;
        assert_eq!(refused.status, 422, "{bank}");
        assert_eq!(
            refused.json()["errors"]["bank"],
            "must be CIC or CREDIT_MUTUEL",
            "{bank}"
        );
    }
    assert!(sidecar.received_requests().await.unwrap().is_empty());
}

/// The member's accounts at the other site are another connection's: a sync does not close them.
#[tokio::test]
async fn a_credit_mutuel_sync_leaves_the_accounts_imported_from_cic_alone() {
    let sidecar = MockServer::start().await;
    answer_credit_mutuel(
        &sidecar,
        "/accounts/listing",
        json!({ "sessionState": "state-1" }),
        listing(
            vec![account("2", "LIVRET_A", "10")],
            &["CHECKING", "SAVINGS"],
        ),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    insert_account(&app, member_id, "cic_1", "LIVRET_A", "50").await;
    store_credentials(
        &app,
        member_id,
        "state-1",
        json!({ "login": LOGIN, "password": "secret", "bank": CREDIT_MUTUEL }),
    )
    .await;

    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;

    assert_eq!(status(&client).await["syncStatus"], "SUCCESS");
    assert_eq!(
        balances(&app).await,
        vec![("cic_1".into(), d("50")), ("cic_2".into(), d("10"))]
    );
}

#[tokio::test]
async fn editing_the_provider_does_not_hide_an_account_from_its_sites_sync() {
    let sidecar = MockServer::start().await;
    let both = &["CHECKING", "SAVINGS"];
    answer(
        &sidecar,
        "/accounts/listing",
        listing(
            vec![
                account("1", "CHECKING", "10"),
                account("gone", "LIVRET_A", "80"),
            ],
            both,
        ),
    )
    .await;
    let app = app_with_sidecar(URL, &sidecar).await;
    let (client, member_id) = admin(&app).await;
    seed_account(
        &app,
        member_id,
        "cic_kept_by_hand",
        "Livret",
        "SAVINGS",
        "CIC",
        true,
    )
    .await;
    login(&sidecar, &app, &client).await;
    let provider = edit_account(&app, &client, "cic_gone", "LIVRET_A", Some("My label")).await;
    assert_eq!(provider, "CIC");

    sidecar.reset().await;
    answer(
        &sidecar,
        "/accounts/listing",
        listing(vec![account("1", "CHECKING", "10")], both),
    )
    .await;
    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;

    assert_eq!(status(&client).await["syncStatus"], "SUCCESS");
    assert_eq!(
        balances(&app).await,
        vec![
            ("cic_1".into(), d("10")),
            ("cic_gone".into(), d("0")),
            ("cic_kept_by_hand".into(), d("50")),
        ]
    );

    // Converted to a type kept by hand, the account leaves its sync and takes any provider.
    let lender = edit_account(&app, &client, "cic_gone", "PEER_LOAN", Some("Paul")).await;
    assert_eq!(lender, "Paul");
}

const SELECTION: &str = "/api/cic/selection";

fn held_account(id: &str, holder: &str, kind: &str, amount: &str) -> Value {
    let mut row = account(id, kind, amount);
    row["name"] = json!("Contrat test");
    row["holder"] = json!(holder);
    row
}

async fn selection(client: &Client) -> Value {
    let response = client.get(SELECTION).send().await;
    assert_eq!(response.status, 200);
    response.json()
}

async fn choose(client: &Client, current: &Value, ids: &[Value]) -> u16 {
    client
        .put(SELECTION)
        .json(&json!({"revision":current["revision"], "selectedIds":ids}))
        .send()
        .await
        .status
        .as_u16()
}

#[tokio::test]
async fn credit_mutuel_waits_for_a_choice_when_several_holders_share_the_login() {
    let bank = MockServer::start().await;
    let app = app_with_sidecar(URL, &bank).await;
    let (client, id) = admin(&app).await;
    store_credentials(
        &app,
        id,
        "session",
        json!({"login":LOGIN,"password":"secret","bank":CREDIT_MUTUEL}),
    )
    .await;
    answer(
        &bank,
        "/accounts/listing",
        listing(
            vec![
                held_account("1234567801", "Sam Test", "CHECKING", "10"),
                held_account("1234567802", "Lou Test", "LIVRET_A", "20"),
                held_account("1234567803", "Sam Test", "LOAN", "-42.75"),
            ],
            &["CHECKING", "SAVINGS", "LOAN"],
        ),
    )
    .await;
    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;
    assert_eq!(status(&client).await["syncStatus"], "SUCCESS");
    assert!(balances(&app).await.is_empty());
    let choices = selection(&client).await;
    assert_eq!(choices["bank"], "CREDIT_MUTUEL");
    assert_eq!(choices["needsReview"], true);
    assert!(!choices.to_string().contains("12345678"));
    assert!(!choices.to_string().contains("42.75"));
    let items = choices["accounts"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert!(items.iter().all(|item| item["selected"] == false));
    let selected: Vec<_> = items
        .iter()
        .filter(|a| a["holder"] == "Sam Test")
        .map(|a| a["id"].clone())
        .collect();
    assert_eq!(selected.len(), 2);
    assert_eq!(choose(&client, &choices, &selected).await, 200);
    assert_eq!(selection(&client).await["needsReview"], false);
    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;
    assert_eq!(
        balances(&app).await,
        vec![
            ("cic_1234567801".into(), d("10")),
            ("cic_1234567803".into(), d("42.75"))
        ]
    );
    let stored: String = picsou::db::query_scalar(
        "SELECT encrypted_selection FROM cic_account_selection WHERE member_id=$1 AND bank='CREDIT_MUTUEL'",
    )
    .bind(id)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert!(!stored.contains("Sam Test"));
    assert!(!app.state.crypto.decrypt(&stored).unwrap().contains("42.75"));
}

#[tokio::test]
async fn cic_loan_payment_links_are_reversible_without_activating_the_payer_or_triggering_a_sync() {
    let bank = MockServer::start().await;
    let app = app_with_sidecar(URL, &bank).await;
    let (client, id) = admin(&app).await;
    store_with_credentials(&app, id, "state").await;
    let accounts = vec![
        held_account("1234567801", "Sam Test", "CHECKING", "42"),
        held_account("1234567802", "Lou Test", "LIVRET_A", "32"),
        account("loan_1234567803", "LOAN", "250"),
        held_account("loan_1234567804", "Lou Test", "LOAN", "85"),
    ];
    answer(
        &bank,
        "/accounts/listing",
        listing(accounts.clone(), &["CHECKING", "SAVINGS", "LOAN"]),
    )
    .await;
    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;
    let before = selection(&client).await;
    assert_eq!(before["canFindPaymentAccount"], false);
    let key = |i: usize| before["accounts"][i]["id"].as_str().unwrap();
    let post = |revision: &Value, loan: &str, payment: Value| json!({"revision":revision,"selectedIds":[],"paymentAccounts":{(loan):payment}});
    for (loan, pay) in [
        ("other", key(0)),
        (key(2), "other"),
        (key(2), key(1)),
        (key(2), key(2)),
        (key(3), key(0)),
        (key(0), key(1)),
    ] {
        let change = post(&before["revision"], loan, json!(pay));
        assert_eq!(client.put(SELECTION).json(&change).send().await.status, 400);
    }
    assert_eq!(selection(&client).await, before);
    let change = post(&before["revision"], key(2), json!(key(0)));
    let linked = client.put(SELECTION).json(&change).send().await.json();
    assert_eq!(linked["accounts"][2]["paymentAccountId"], key(0));
    assert_eq!(choose(&client, &linked, &[]).await, 200);
    let still_linked = selection(&client).await;
    assert_eq!(still_linked["accounts"][2]["paymentAccountId"], key(0));
    let clear = post(&still_linked["revision"], key(2), Value::Null);
    assert_eq!(client.put(SELECTION).json(&clear).send().await.status, 200);
    assert!(
        selection(&client).await["accounts"][2]
            .get("paymentAccountId")
            .is_none()
    );
    assert!(balances(&app).await.is_empty());
    assert_eq!(bank.received_requests().await.unwrap().len(), 1);

    // A real borrower returned later takes priority over a previously selected payer.
    let change = post(&selection(&client).await["revision"], key(2), json!(key(0)));
    assert_eq!(client.put(SELECTION).json(&change).send().await.status, 200);
    bank.reset().await;
    let mut named = accounts;
    named[2]["holder"] = json!("Lou Test");
    answer(
        &bank,
        "/accounts/listing",
        listing(named, &["CHECKING", "SAVINGS", "LOAN"]),
    )
    .await;
    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;
    let latest = selection(&client).await;
    assert_eq!(latest["accounts"][2]["holder"], "Lou Test");
    assert!(latest["accounts"][2].get("paymentAccountId").is_none());
    assert!(balances(&app).await.is_empty());
}

#[tokio::test]
async fn cic_loan_refreshes_the_payer_identity_without_resuming_a_paused_account() {
    let bank = MockServer::start().await;
    let app = app_with_sidecar(URL, &bank).await;
    let (client, id) = admin(&app).await;
    store_with_credentials(&app, id, "state").await;
    let sync = async |payer: Value| {
        bank.reset().await;
        answer(
            &bank,
            "/accounts/listing",
            listing(
                vec![payer, account("loan_1234567803", "LOAN", "250")],
                &["CHECKING", "LOAN"],
            ),
        )
        .await;
        assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
        settle(&app).await;
        selection(&client).await
    };
    let before = sync(held_account("1234567801", "Sam Test", "CHECKING", "42")).await;
    let payer = &before["accounts"][0]["id"];
    let loan = &before["accounts"][1]["id"];
    let link = json!({"revision":before["revision"],"selectedIds":[loan],
        "paymentAccounts":{(loan.as_str().unwrap()):payer}});
    assert_eq!(client.put(SELECTION).json(&link).send().await.status, 200);
    let renamed = sync(held_account("1234567801", "Lou Test", "CHECKING", "999")).await;
    assert_eq!(renamed["accounts"][0]["selected"], false);
    assert_eq!(renamed["accounts"][0]["holder"], "Lou Test");
    assert_eq!(renamed["accounts"][1]["paymentAccountId"], *payer);
    let unnamed = sync(account("1234567801", "CHECKING", "999")).await;
    assert!(unnamed["accounts"][0].get("holder").is_none());
    assert!(unnamed["accounts"][1].get("paymentAccountId").is_none());
    assert_eq!(unnamed["accounts"][1]["selected"], true);
    assert_eq!(
        balances(&app).await,
        vec![("cic_loan_1234567803".into(), d("250"))]
    );
}

#[tokio::test]
async fn a_paused_account_is_hidden_and_keeps_its_balance_and_history_until_resumed() {
    let bank = MockServer::start().await;
    let app = app_with_sidecar(URL, &bank).await;
    let (client, member_id) = admin(&app).await;
    answer(
        &bank,
        "/accounts/listing",
        listing(
            vec![
                account("101", "CHECKING", "11"),
                account("102", "LIVRET_A", "22"),
            ],
            &["CHECKING", "SAVINGS"],
        ),
    )
    .await;
    login(&bank, &app, &client).await;
    let before = selection(&client).await;
    let first = before["accounts"][0]["id"].clone();
    let both = [first.clone(), before["accounts"][1]["id"].clone()];
    assert_eq!(choose(&client, &before, &[first]).await, 200);
    let shown = client.get("/api/accounts").send().await.json();
    assert_eq!(shown.as_array().unwrap().len(), 1);
    let all = client
        .get("/api/accounts?includeHidden=true")
        .send()
        .await
        .json();
    assert_eq!(all.as_array().unwrap().len(), 2);
    assert_eq!(
        all.as_array()
            .unwrap()
            .iter()
            .filter(|a| a["hidden"] == true)
            .count(),
        1
    );
    bank.reset().await;
    answer(
        &bank,
        "/accounts/listing",
        listing(
            vec![
                account("101", "CHECKING", "13"),
                account("102", "LIVRET_A", "999"),
                account("103", "SAVINGS", "50"),
            ],
            &["CHECKING", "SAVINGS"],
        ),
    )
    .await;
    app.clock.advance(std::time::Duration::from_secs(86400));
    picsou::connectors::cic::resync_reporting(&app.state, member_id).await;
    settle(&app).await;
    assert_eq!(
        balances(&app).await,
        vec![("cic_101".into(), d("13")), ("cic_102".into(), d("22"))]
    );
    assert_eq!(
        count(&app, "SELECT count(*) FROM balance_snapshot").await,
        3
    );
    // The local access token expired overnight. The bank session was reused.
    let client = app.login_admin().await;
    let after = selection(&client).await;
    assert_eq!(after["needsReview"], true);
    assert_eq!(after["accounts"][2]["selected"], false);
    assert_eq!(choose(&client, &after, &both).await, 200);
    assert_eq!(
        client
            .get("/api/accounts")
            .send()
            .await
            .json()
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;
    assert_eq!(
        balances(&app).await,
        vec![("cic_101".into(), d("13")), ("cic_102".into(), d("999"))]
    );
    assert_eq!(
        count(&app, "SELECT count(*) FROM balance_snapshot").await,
        4
    );
}

#[tokio::test]
async fn cic_selection_handles_existing_accounts_without_a_bank_call_and_rejects_stale_or_foreign_edits()
 {
    let bank = MockServer::start().await;
    let app = app_with_sidecar(URL, &bank).await;
    let (owner, id) = admin(&app).await;
    let (other, other_id) = member(&app, "other").await;
    let anonymous = app.client();
    assert_eq!(anonymous.get(SELECTION).send().await.status, 401);
    assert_eq!(
        choose(&anonymous, &json!({"revision":"invalid"}), &[]).await,
        401
    );
    store_with_credentials(&app, id, "one").await;
    insert_account(&app, id, "cic_12345678", "CHECKING", "27").await;
    let before = selection(&owner).await;
    assert_eq!(before["accounts"][0]["lastDigits"], "5678");
    assert_eq!(before["accounts"][0]["selected"], true);
    assert!(before["accounts"][0].get("holder").is_none());
    assert_eq!(other.get(SELECTION).send().await.status, 404);
    store_with_credentials(&app, other_id, "two").await;
    let foreign = selection(&other).await;
    assert_eq!(foreign["accounts"], json!([]));
    let key = before["accounts"][0]["id"].clone();
    assert_eq!(
        choose(&other, &foreign, std::slice::from_ref(&key)).await,
        400
    );
    assert_eq!(choose(&owner, &before, &[key.clone(), key]).await, 400);
    assert_eq!(choose(&owner, &before, &[]).await, 200);
    assert_eq!(choose(&owner, &before, &[]).await, 409);
    assert_eq!(owner.get("/api/accounts").send().await.json(), json!([]));
    assert!(bank.received_requests().await.unwrap().is_empty());
    answer(
        &bank,
        "/accounts/listing",
        listing(
            vec![account("999", "LIVRET_A", "17")],
            &["CHECKING", "SAVINGS"],
        ),
    )
    .await;
    assert_eq!(owner.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;
    assert_eq!(balances(&app).await, vec![("cic_12345678".into(), d("27"))]);
}

#[tokio::test]
async fn a_selection_saved_during_the_bank_request_wins_and_preserves_manual_visibility() {
    use std::time::Duration;
    let bank = MockServer::start().await;
    let app = app_with_sidecar(URL, &bank).await;
    let (client, id) = admin(&app).await;
    store_with_credentials(&app, id, "one").await;
    insert_account(&app, id, "cic_101", "LIVRET_A", "27").await;
    let old = client.get("/api/accounts").send().await.json();
    let path_visibility = format!("/api/accounts/{}/visibility", old[0]["id"]);
    assert_eq!(
        client
            .put(&path_visibility)
            .json(&json!({"hidden":true}))
            .send()
            .await
            .status,
        200
    );
    let initial = selection(&client).await;
    let in_flight = std::sync::Arc::new(tokio::sync::Notify::new());
    Mock::given(method("POST"))
        .and(path("/accounts/listing"))
        .respond_with(super::support::DelayedNotify {
            in_flight: in_flight.clone(),
            delay: Duration::from_millis(450),
            body: listing(
                vec![
                    account("101", "LIVRET_A", "9999"),
                    held_account("202", "N° 23456789", "CHECKING", "50"),
                ],
                &["SAVINGS", "CHECKING"],
            ),
        })
        .mount(&bank)
        .await;
    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    tokio::time::timeout(Duration::from_secs(5), in_flight.notified())
        .await
        .expect("listing request");
    assert_eq!(choose(&client, &initial, &[]).await, 200);
    settle(&app).await;
    assert_eq!(status(&client).await["syncStatus"], "SUCCESS");
    assert_eq!(balances(&app).await, vec![("cic_101".into(), d("27"))]);
    assert_eq!(
        count(&app, "SELECT count(*) FROM balance_snapshot").await,
        0
    );
    let current = selection(&client).await;
    assert_eq!(current["accounts"].as_array().unwrap().len(), 2);
    assert!(!current.to_string().contains("23456789"));
    assert_eq!(
        choose(&client, &current, &[initial["accounts"][0]["id"].clone()]).await,
        200
    );
    assert_eq!(client.get("/api/accounts").send().await.json(), json!([]));
    // A proposed, never imported account must disappear if access has been revoked.
    bank.reset().await;
    answer(
        &bank,
        "/accounts/listing",
        listing(
            vec![account("101", "LIVRET_A", "45")],
            &["SAVINGS", "CHECKING"],
        ),
    )
    .await;
    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;
    assert_eq!(
        selection(&client).await["accounts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(balances(&app).await, vec![("cic_101".into(), d("45"))]);
    assert_eq!(client.get("/api/accounts").send().await.json(), json!([]));
}

#[tokio::test]
async fn an_unreadable_selection_never_reactivates_excluded_accounts() {
    let bank = MockServer::start().await;
    let app = app_with_sidecar(URL, &bank).await;
    let (client, id) = admin(&app).await;
    store_with_credentials(&app, id, "one").await;
    insert_account(&app, id, "cic_01", "LIVRET_A", "41").await;
    let initial = selection(&client).await;
    assert_eq!(choose(&client, &initial, &[]).await, 200);
    picsou::db::query(
        "UPDATE cic_account_selection SET encrypted_selection = 'unreadable' WHERE member_id = $1",
    )
    .bind(id)
    .execute(&app.state.db)
    .await
    .unwrap();
    answer(
        &bank,
        "/accounts/listing",
        listing(vec![account("01", "LIVRET_A", "77")], &["SAVINGS"]),
    )
    .await;
    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;
    assert_eq!(status(&client).await["syncStatus"], "FAILED");
    assert_eq!(balances(&app).await, vec![("cic_01".into(), d("41"))]);
    assert_eq!(client.get("/api/accounts").send().await.json(), json!([]));
}

#[tokio::test]
async fn credit_mutuel_cannot_take_over_a_cic_account_with_the_same_number() {
    let bank = MockServer::start().await;
    let app = app_with_sidecar(URL, &bank).await;
    let (client, id) = admin(&app).await;
    insert_account(&app, id, "cic_101", "CHECKING", "45").await;
    store_credentials(
        &app,
        id,
        "one",
        json!({"login":LOGIN,"password":"secret","bank":CREDIT_MUTUEL}),
    )
    .await;
    answer(
        &bank,
        "/accounts/listing",
        listing(vec![account("101", "CHECKING", "2543")], &["CHECKING"]),
    )
    .await;
    assert_eq!(client.post("/api/cic/sync").send().await.status, 202);
    settle(&app).await;
    assert_eq!(status(&client).await["lastSyncError"], "INVALID_DATA");
    assert_eq!(balances(&app).await, vec![("cic_101".into(), d("45"))]);
    assert_eq!(selection(&client).await["accounts"], json!([]));
}
