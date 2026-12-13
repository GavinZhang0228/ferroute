//! 网页控制台接口（/api）的测试：登录、权限、令牌和渠道的管理，以及改完马上对 /v1 生效。

mod common;

use common::{ADMIN_PASSWORD, ALICE_PASSWORD, TestGateway, channel, json_body};
use reqwest::Method;
use serde_json::{Value, json};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn gateway() -> (MockServer, TestGateway) {
    let upstream = MockServer::start().await;
    let gw = TestGateway::start_with(vec![channel("a", &upstream, 0)], true).await;
    (upstream, gw)
}

fn completion() -> Value {
    json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "hi"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 1000, "completion_tokens": 500},
    })
}

async fn mock_completion(upstream: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(completion()))
        .mount(upstream)
        .await;
}

fn hello(model: &str) -> Value {
    json!({"model": model, "messages": [{"role": "user", "content": "hello"}]})
}

#[tokio::test]
async fn logs_in_and_out() {
    let (_upstream, gw) = gateway().await;

    let wrong = gw.post_json("/api/login", None, &json!({"username": "alice", "password": "wrong"})).await;
    assert_eq!(wrong.status(), 401);
    assert_eq!(json_body(wrong).await["error"], "用户名或密码不对");
    let unknown = gw.post_json("/api/login", None, &json!({"username": "nobody", "password": "x"})).await;
    assert_eq!(unknown.status(), 401, "用户名不存在和密码不对是同一个提示");

    let response = gw.post_json("/api/login", None, &json!({"username": "ALICE", "password": ALICE_PASSWORD})).await;
    assert_eq!(response.status(), 200, "用户名不区分大小写");
    let set_cookie = response.headers()["set-cookie"].to_str().unwrap().to_owned();
    assert!(set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Lax"), "{set_cookie}");
    let me = json_body(response).await;
    assert_eq!((me["username"].as_str(), me["role"].as_str()), (Some("alice"), Some("user")));
    assert!(me.get("password_hash").is_none(), "不能把密码哈希发给网页");

    let cookie = set_cookie.split(';').next().unwrap();
    assert_eq!(json_body(gw.get("/api/me", Some(cookie)).await).await["display_name"], "爱丽丝");

    let logout = gw.post_json("/api/logout", Some(cookie), &json!({})).await;
    assert_eq!(logout.status(), 204);
    assert!(logout.headers()["set-cookie"].to_str().unwrap().contains("Max-Age=0"));
    assert_eq!(gw.get("/api/me", Some(cookie)).await.status(), 401, "退出后 cookie 失效");
    assert_eq!(gw.get("/api/me", None).await.status(), 401);
}

#[tokio::test]
async fn locks_out_after_too_many_wrong_passwords() {
    let (_upstream, gw) = gateway().await;
    for _ in 0..10 {
        let response = gw.post_json("/api/login", None, &json!({"username": "alice", "password": "wrong"})).await;
        assert_eq!(response.status(), 401);
    }
    let response = gw.post_json("/api/login", None, &json!({"username": "alice", "password": ALICE_PASSWORD})).await;
    assert_eq!(response.status(), 429, "锁住期间密码对了也不行");
}

#[tokio::test]
async fn changing_the_password_signs_out_other_sessions() {
    let (_upstream, gw) = gateway().await;
    let here = gw.login("alice", ALICE_PASSWORD).await;
    let elsewhere = gw.login("alice", ALICE_PASSWORD).await;

    let wrong = json!({"old_password": "wrong", "new_password": "new-password-1"});
    assert_eq!(gw.post_json("/api/me/password", Some(&here), &wrong).await.status(), 400);
    let short = json!({"old_password": ALICE_PASSWORD, "new_password": "short"});
    assert_eq!(gw.post_json("/api/me/password", Some(&here), &short).await.status(), 400);

    let change = json!({"old_password": ALICE_PASSWORD, "new_password": "new-password-1"});
    assert_eq!(gw.post_json("/api/me/password", Some(&here), &change).await.status(), 204);
    assert_eq!(gw.get("/api/me", Some(&here)).await.status(), 200, "当前这次登录保留");
    assert_eq!(gw.get("/api/me", Some(&elsewhere)).await.status(), 401, "别处的登录失效");
    gw.login("alice", "new-password-1").await;
}

#[tokio::test]
async fn users_manage_their_own_tokens_and_changes_apply_at_once() {
    let (upstream, gw) = gateway().await;
    mock_completion(&upstream).await;
    let alice = gw.login("alice", ALICE_PASSWORD).await;

    let created = gw.post_json("/api/me/tokens", Some(&alice), &json!({"name": "项目 A"})).await;
    assert_eq!(created.status(), 201);
    let created = json_body(created).await;
    let key = created["key"].as_str().unwrap().to_owned();
    let id = created["token"]["id"].as_i64().unwrap();
    assert_eq!(created["token"]["models"], json!(["*"]));

    // 新令牌马上能用
    assert_eq!(gw.chat_with(&key, hello("test/chat")).await.status(), 200);
    let listed = json_body(gw.get("/api/me/tokens", Some(&alice)).await).await;
    assert_eq!(listed.as_array().unwrap().len(), 2);
    assert!(listed.to_string().find(&key).is_none(), "列表里不能有令牌明文");

    // 停用马上生效
    let off =
        gw.send_json(Method::PATCH, &format!("/api/me/tokens/{id}"), Some(&alice), &json!({"enabled": false})).await;
    assert_eq!(off.status(), 200);
    assert_eq!(gw.chat_with(&key, hello("test/chat")).await.status(), 401);

    let deleted =
        gw.client.delete(gw.url(&format!("/api/me/tokens/{id}"))).header("cookie", &alice).send().await.unwrap();
    assert_eq!(deleted.status(), 204);
    assert_eq!(json_body(gw.get("/api/me/tokens", Some(&alice)).await).await.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn users_cannot_touch_other_peoples_tokens_or_admin_pages() {
    let (_upstream, gw) = gateway().await;
    let admin = gw.login("admin", ADMIN_PASSWORD).await;
    let alice = gw.login("alice", ALICE_PASSWORD).await;

    let admins_token = json_body(gw.post_json("/api/me/tokens", Some(&admin), &json!({"name": "ops"})).await).await;
    let id = admins_token["token"]["id"].as_i64().unwrap();
    let response =
        gw.send_json(Method::PATCH, &format!("/api/me/tokens/{id}"), Some(&alice), &json!({"enabled": false})).await;
    assert_eq!(response.status(), 404, "别人的令牌当作不存在");

    for path in ["/api/admin/users", "/api/admin/channels", "/api/admin/usage", "/api/admin/tokens"] {
        assert_eq!(gw.get(path, Some(&alice)).await.status(), 403, "{path}");
        assert_eq!(gw.get(path, None).await.status(), 401, "{path}");
    }
}

#[tokio::test]
async fn rejects_cross_site_writes() {
    let (_upstream, gw) = gateway().await;
    let alice = gw.login("alice", ALICE_PASSWORD).await;
    let body = json!({"name": "evil"}).to_string();

    let from_other_site = gw
        .client
        .post(gw.url("/api/me/tokens"))
        .header("cookie", &alice)
        .header("content-type", "application/json")
        .header("origin", "https://evil.example.com")
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(from_other_site.status(), 403);

    let fetch_metadata = gw
        .client
        .post(gw.url("/api/me/tokens"))
        .header("cookie", &alice)
        .header("content-type", "application/json")
        .header("sec-fetch-site", "cross-site")
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(fetch_metadata.status(), 403);

    let same_origin = gw
        .client
        .post(gw.url("/api/me/tokens"))
        .header("cookie", &alice)
        .header("content-type", "application/json")
        .header("origin", &gw.base)
        .header("sec-fetch-site", "same-origin")
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(same_origin.status(), 201);

    // 控制台接口不开放 CORS
    let preflight = gw
        .client
        .request(Method::OPTIONS, gw.url("/api/me/tokens"))
        .header("origin", "https://evil.example.com")
        .header("access-control-request-method", "POST")
        .send()
        .await
        .unwrap();
    assert!(preflight.headers().get("access-control-allow-origin").is_none());
}

#[tokio::test]
async fn admins_add_channels_and_prices_that_apply_at_once() {
    let (_old, gw) = gateway().await;
    let admin = gw.login("admin", ADMIN_PASSWORD).await;
    let upstream = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer sk-new-upstream-000000"))
        .respond_with(ResponseTemplate::new(200).set_body_json(completion()))
        .mount(&upstream)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "vendor-x"}, {"id": "vendor-y"}]})),
        )
        .mount(&upstream)
        .await;

    let new_channel = json!({
        "name": "new",
        "base_url": format!("{}/v1", upstream.uri()),
        "models": {"new/model": "vendor-x"},
        "priority": 5,
        "add_keys": ["sk-new-upstream-000000"],
    });
    let response = gw.post_json("/api/admin/channels", Some(&admin), &new_channel).await;
    assert_eq!(response.status(), 201);
    let view = json_body(response).await;
    assert_eq!(view["keys"], json!(["sk-new-…0000"]), "key 只显示开头和末尾");
    let id = view["id"].as_i64().unwrap();

    let test = json_body(gw.post_json(&format!("/api/admin/channels/{id}/test"), Some(&admin), &json!({})).await).await;
    assert_eq!(test["ok"], true);
    assert_eq!(test["models"], json!(["vendor-x", "vendor-y"]));

    let price = json!({"input_per_mtok": 3.0, "output_per_mtok": 6.0});
    let response = gw.send_json(Method::PUT, "/api/admin/prices/new/model", Some(&admin), &price).await;
    assert_eq!(response.status(), 204, "模型名里的斜杠放在路径里");

    // 给 alice 建一个能用新模型的令牌（alice 原来的令牌只能用 test/chat）
    let alice_id = json_body(gw.get("/api/admin/users", Some(&admin)).await)
        .await
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "alice")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let token = json_body(
        gw.post_json("/api/admin/tokens", Some(&admin), &json!({"user_id": alice_id, "name": "新模型"})).await,
    )
    .await;
    let key = token["key"].as_str().unwrap();
    let response = gw.chat_with(key, hello("new/model")).await;
    assert_eq!(response.status(), 200, "新渠道马上能用");

    gw.wait_for_usage(1).await;
    let catalog = json_body(gw.get("/api/admin/models", Some(&admin)).await).await;
    let row = catalog["models"].as_array().unwrap().iter().find(|m| m["model"] == "new/model").unwrap().clone();
    assert_eq!(row["price"]["input_per_mtok"], 3.0);
    assert_eq!(row["channels"][0]["upstream"], "vendor-x");

    let summary = json_body(gw.get("/api/admin/usage?tz=480", Some(&admin)).await).await;
    assert_eq!(summary["totals"]["requests"], 1);
    let cost = summary["totals"]["cost"].as_f64().unwrap();
    assert!((cost - (1000.0 * 3.0 + 500.0 * 6.0) / 1e6).abs() < 1e-12, "按新价格计费：{cost}");
    assert_eq!(summary["by_user"][0]["label"], "爱丽丝");
    assert_eq!(summary["by_channel"][0]["label"], "new");

    // 停用渠道马上生效
    let mut off = new_channel.clone();
    off["enabled"] = json!(false);
    off["add_keys"] = json!([]);
    off["keep_keys"] = json!([0]);
    let response = gw.send_json(Method::PUT, &format!("/api/admin/channels/{id}"), Some(&admin), &off).await;
    assert_eq!(response.status(), 200);
    assert_eq!(gw.chat_with(key, hello("new/model")).await.status(), 404);
}

#[tokio::test]
async fn admins_manage_accounts() {
    let (_upstream, gw) = gateway().await;
    let admin = gw.login("admin", ADMIN_PASSWORD).await;

    let created = gw.post_json("/api/admin/users", Some(&admin), &json!({"username": "bob", "team": "研发"})).await;
    assert_eq!(created.status(), 201);
    let created = json_body(created).await;
    let password = created["password"].as_str().expect("没填密码就随机生成一个").to_owned();
    let bob_id = created["id"].as_i64().unwrap();
    let bob = gw.login("bob", &password).await;
    assert_eq!(json_body(gw.get("/api/me", Some(&bob)).await).await["team"], "研发");

    let duplicate = gw.post_json("/api/admin/users", Some(&admin), &json!({"username": "BOB"})).await;
    assert_eq!(duplicate.status(), 409);

    let reset =
        json_body(gw.post_json(&format!("/api/admin/users/{bob_id}/password"), Some(&admin), &json!({})).await).await;
    assert_eq!(gw.get("/api/me", Some(&bob)).await.status(), 401, "重置密码后原来的登录失效");
    gw.login("bob", reset["password"].as_str().unwrap()).await;

    let admin_id = json_body(gw.get("/api/me", Some(&admin)).await).await["id"].as_i64().unwrap();
    let response = gw
        .send_json(Method::PATCH, &format!("/api/admin/users/{admin_id}"), Some(&admin), &json!({"role": "user"}))
        .await;
    assert_eq!(response.status(), 400, "不能去掉最后一个管理员");
    let response = gw
        .client
        .delete(gw.url(&format!("/api/admin/users/{admin_id}")))
        .header("cookie", &admin)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 400, "不能删除自己");

    let response = gw
        .send_json(Method::PATCH, &format!("/api/admin/users/{bob_id}"), Some(&admin), &json!({"enabled": false}))
        .await;
    assert_eq!(response.status(), 200);
    let response = gw.post_json("/api/login", None, &json!({"username": "bob", "password": reset["password"]})).await;
    assert_eq!(response.status(), 403, "停用的账号不能登录");
}

#[tokio::test]
async fn users_see_their_own_usage_and_logs() {
    let (upstream, gw) = gateway().await;
    mock_completion(&upstream).await;
    assert_eq!(gw.chat(hello("test/chat")).await.status(), 200);
    gw.wait_for_usage(1).await;
    let alice = gw.login("alice", ALICE_PASSWORD).await;

    let summary = json_body(gw.get("/api/me/usage?tz=480", Some(&alice)).await).await;
    assert_eq!(summary["currency"], "¥");
    assert_eq!(summary["totals"]["requests"], 1);
    assert_eq!(summary["by_token"][0]["label"], "alice-test");
    assert!(summary.get("by_user").is_none(), "个人页没有按人统计");

    let logs = json_body(gw.get("/api/me/logs", Some(&alice)).await).await;
    let entry = &logs["entries"][0];
    assert_eq!((entry["prompt_tokens"].as_u64(), entry["completion_tokens"].as_u64()), (Some(1000), Some(500)));
    assert!(entry["channel"].is_null(), "使用者看不到用的是哪个上游账号");

    let admin = gw.login("admin", ADMIN_PASSWORD).await;
    let mine = json_body(gw.get("/api/me/usage", Some(&admin)).await).await;
    assert_eq!(mine["totals"]["requests"], 0, "个人页只算自己的");
    let logs = json_body(gw.get("/api/admin/logs", Some(&admin)).await).await;
    assert_eq!(logs["entries"][0]["channel"], "a", "管理页看得到渠道");

    let models = json_body(gw.get("/api/me/models", Some(&alice)).await).await;
    let names: Vec<&str> = models["models"].as_array().unwrap().iter().map(|m| m["model"].as_str().unwrap()).collect();
    assert_eq!(names, ["test/chat", "test/other"]);
    assert_eq!(models["models"][0]["price"]["output_per_mtok"], 2.0);

    let bad = gw.get("/api/me/usage?from=yesterday", Some(&alice)).await;
    assert_eq!(bad.status(), 400);
}

#[tokio::test]
async fn unknown_paths_and_the_web_page() {
    let (_upstream, gw) = gateway().await;
    let api = gw.get("/api/nothing", None).await;
    assert_eq!(api.status(), 404);
    assert_eq!(json_body(api).await["error"], "接口不存在");
    let v1 = gw.get("/v1/nothing", None).await;
    assert_eq!(v1.status(), 404);
    assert_eq!(json_body(v1).await["error"]["code"], "unknown_url");
    assert_eq!(gw.get("/missing.js", None).await.status(), 404);

    // 网页可能还没编译（web/dist 不存在），这时返回 503 和提示
    let page = gw.get("/admin/users", None).await;
    match page.status().as_u16() {
        200 => {
            assert!(page.headers()["content-type"].to_str().unwrap().starts_with("text/html"));
            assert!(page.headers()["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"));
        }
        503 => assert!(page.text().await.unwrap().contains("npm run build")),
        status => panic!("意外的状态码 {status}"),
    }
}
