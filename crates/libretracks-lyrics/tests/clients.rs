//! Plan lyrics-sync, paso 05: lo que cada cliente manda por la red y cómo
//! entiende los errores, contra el servidor de `libretracks-test-http`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use libretracks_core::LyricsSoftware;
use libretracks_lyrics::clients::{client_for, Connection, LyricsClient};
use libretracks_lyrics::plan::LyricsCommand;
use libretracks_lyrics::LyricsError;
use libretracks_test_http::{serve, Request, Response};

fn fixture(path: &str) -> String {
    let full = format!("{}/tests/fixtures/{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&full).expect(&full)
}

#[derive(Debug, Clone, PartialEq)]
struct Seen {
    method: String,
    target: String,
    authorization: Option<String>,
    body: String,
}

type Log = Arc<Mutex<Vec<Seen>>>;

async fn server<H>(handler: H) -> (Connection, Log)
where
    H: Fn(&Request) -> Option<Response> + Send + Sync + 'static,
{
    let log: Log = Arc::default();
    let seen = Arc::clone(&log);
    let base = serve(move |request, _| {
        seen.lock().unwrap().push(Seen {
            method: request.method.clone(),
            target: request.target.clone(),
            authorization: request.headers.get("authorization").cloned(),
            body: String::from_utf8_lossy(&request.body).into_owned(),
        });
        handler(&request)
    })
    .await;
    let port = base.rsplit(':').next().unwrap().parse().unwrap();
    (
        Connection {
            host: "127.0.0.1".into(),
            port,
            token: None,
        },
        log,
    )
}

fn client(software: LyricsSoftware, connection: Connection) -> Box<dyn LyricsClient> {
    client_for(software, connection).unwrap()
}

fn json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).unwrap()
}

#[tokio::test]
async fn propresenter_requests() {
    let (connection, log) = server(|request| match request.target.as_str() {
        "/version" => Response::json(200, fixture("propresenter/version.json")),
        "/v1/libraries" => Response::json(200, fixture("propresenter/libraries.json")),
        "/v1/library/LIB-1" => Response::json(200, fixture("propresenter/library.json")),
        "/v1/presentation/PRES-WAYMAKER" => {
            Response::json(200, fixture("propresenter/presentation.json"))
        }
        "/v1/presentation/slide_index" => Response::json(
            200,
            r#"{"presentation_index":{"index":3,"presentation_id":{"uuid":"PRES-WAYMAKER","name":"Way Maker","index":0}}}"#,
        ),
        _ => Response::json(204, ""),
    })
    .await;
    let pp = client(LyricsSoftware::ProPresenter, connection);
    let probe = pp.probe().await.unwrap();
    assert_eq!(probe.version, "ProPresenter 7.16");
    assert_eq!(probe.presentations, 2);
    assert_eq!(pp.structure("PRES-WAYMAKER").await.unwrap().entries.len(), 6);
    let id = "PRES-WAYMAKER".to_string();
    for command in [
        LyricsCommand::Section {
            presentation_id: id.clone(),
            group_label: "Pre-Coro 2".into(),
            index: 0,
        },
        LyricsCommand::Step {
            presentation_id: id.clone(),
            index: None,
        },
        LyricsCommand::Step {
            presentation_id: id.clone(),
            index: Some(4),
        },
        LyricsCommand::Prepare {
            presentation_id: id.clone(),
        },
        LyricsCommand::Clear,
    ] {
        pp.send(&command).await.unwrap();
    }
    let current = pp.current().await.unwrap().unwrap();
    assert_eq!(current.index, Some(3));
    assert_eq!(current.presentation_id.as_deref(), Some("PRES-WAYMAKER"));
    let targets: Vec<String> = log
        .lock()
        .unwrap()
        .iter()
        .filter(|seen| seen.method == "GET")
        .map(|seen| seen.target.clone())
        .collect();
    for expected in [
        "/v1/presentation/PRES-WAYMAKER/group/Pre-Coro%202/trigger",
        "/v1/presentation/PRES-WAYMAKER/next/trigger",
        "/v1/presentation/PRES-WAYMAKER/4/trigger",
        "/v1/presentation/PRES-WAYMAKER/focus",
        "/v1/clear/layer/slide",
    ] {
        assert!(targets.iter().any(|target| target == expected), "{expected} not in {targets:?}");
    }
}

#[tokio::test]
async fn propresenter_encodes_accents_and_reports_404() {
    let (connection, log) = server(|request| {
        if request.target.contains("/group/") {
            Response::json(404, "")
        } else {
            Response::json(204, "")
        }
    })
    .await;
    let pp = client(LyricsSoftware::ProPresenter, connection);
    let error = pp
        .send(&LyricsCommand::Section {
            presentation_id: "P".into(),
            group_label: "Pré-Coro 2".into(),
            index: 0,
        })
        .await
        .unwrap_err();
    assert!(matches!(error, LyricsError::NotFound { .. }), "{error:?}");
    assert_eq!(
        log.lock().unwrap()[0].target,
        "/v1/presentation/P/group/Pr%C3%A9-Coro%202/trigger"
    );
}

#[tokio::test]
async fn freeshow_requests_carry_the_key_and_one_based_indices() {
    let (mut connection, log) = server(|request| {
        let body = json(&String::from_utf8_lossy(&request.body));
        match body["action"].as_str().unwrap() {
            "get_shows" => Response::json(200, fixture("freeshow/get_shows.json")),
            "get_show" => Response::json(200, fixture("freeshow/get_show.json")),
            "get_show_layout" => Response::json(200, fixture("freeshow/get_show_layout.json")),
            "get_output_group_name" => Response::json(200, r#"{"data":"Estribillo"}"#),
            _ => Response::json(204, ""),
        }
    })
    .await;
    connection.token = Some("clave".into());
    let fs = client(LyricsSoftware::FreeShow, connection);
    assert_eq!(fs.probe().await.unwrap().presentations, 2);
    let structure = fs.structure("show-waymaker").await.unwrap();
    assert_eq!(structure.entries[2].first_index, 4);
    fs.send(&LyricsCommand::Section {
        presentation_id: "show-waymaker".into(),
        group_label: "Estribillo".into(),
        index: 7,
    })
    .await
    .unwrap();
    fs.send(&LyricsCommand::Step {
        presentation_id: "show-waymaker".into(),
        index: Some(8),
    })
    .await
    .unwrap();
    fs.send(&LyricsCommand::Prepare {
        presentation_id: "show-waymaker".into(),
    })
    .await
    .unwrap();
    fs.send(&LyricsCommand::Clear).await.unwrap();
    assert_eq!(
        fs.current().await.unwrap().unwrap().label.as_deref(),
        Some("Estribillo")
    );
    let seen = log.lock().unwrap().clone();
    assert!(seen.iter().all(|request| request.method == "POST" && request.target == "/"));
    assert!(seen
        .iter()
        .all(|request| request.authorization.as_deref() == Some("Bearer clave")));
    let bodies: Vec<serde_json::Value> = seen.iter().map(|request| json(&request.body)).collect();
    assert!(bodies.contains(&json(
        r#"{"action":"index_select_slide","showId":"show-waymaker","index":7}"#
    )));
    assert!(bodies.contains(&json(
        r#"{"action":"index_select_slide","showId":"show-waymaker","index":8}"#
    )));
    assert!(bodies.contains(&json(r#"{"action":"id_select_show","id":"show-waymaker"}"#)));
    assert!(bodies.contains(&json(r#"{"action":"clear_slide"}"#)));
}

fn holyrics_action(target: &str) -> String {
    target
        .trim_start_matches("/api/")
        .split('?')
        .next()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn holyrics_requests_carry_the_token_and_lift_the_blank() {
    let (mut connection, log) = server(|request| match holyrics_action(&request.target).as_str() {
        "GetTokenInfo" => Response::json(200, fixture("holyrics/GetTokenInfo.json")),
        "CheckPermissions" => {
            Response::json(200, r#"{"status":"ok","data":{"unauthorized_actions":[]}}"#)
        }
        "GetSongs" => Response::json(200, fixture("holyrics/GetSongs.json")),
        "GetLyrics" => Response::json(200, fixture("holyrics/GetLyrics.json")),
        "GetSlideDescriptions" => Response::json(200, fixture("holyrics/GetSlideDescriptions.json")),
        "GetCurrentPresentation" => Response::json(
            200,
            r#"{"status":"ok","data":{"id":"812","slide_number":4,"slide_description":"Coro"}}"#,
        ),
        _ => Response::json(200, r#"{"status":"ok","data":null}"#),
    })
    .await;
    connection.token = Some("tok en".into());
    let holyrics = client(LyricsSoftware::Holyrics, connection);
    let probe = holyrics.probe().await.unwrap();
    assert_eq!(probe.version, "Holyrics 2.30.0");
    assert_eq!(probe.presentations, 2);
    assert_eq!(holyrics.structure("812").await.unwrap().entries.len(), 8);
    holyrics.send(&LyricsCommand::Clear).await.unwrap();
    holyrics
        .send(&LyricsCommand::Section {
            presentation_id: "812".into(),
            group_label: "Coro".into(),
            index: 6,
        })
        .await
        .unwrap();
    holyrics
        .send(&LyricsCommand::Step {
            presentation_id: "812".into(),
            index: Some(7),
        })
        .await
        .unwrap();
    let current = holyrics.current().await.unwrap().unwrap();
    assert_eq!(current.index, Some(3));
    let seen = log.lock().unwrap().clone();
    assert!(seen
        .iter()
        .all(|request| request.method == "POST" && request.target.ends_with("?token=tok%20en")));
    let sent: Vec<(String, serde_json::Value)> = seen
        .iter()
        .map(|request| (holyrics_action(&request.target), json(&request.body)))
        .collect();
    let after_clear: Vec<&(String, serde_json::Value)> = sent
        .iter()
        .skip_while(|(action, body)| !(action == "SetF10" && body["enable"] == true))
        .collect();
    // «Clear the screen» is F10 (black), lifted before the next lyrics.
    assert_eq!(after_clear[1], &("SetF10".to_string(), json(r#"{"enable":false}"#)));
    assert_eq!(
        after_clear[2],
        &("ShowLyrics".to_string(), json(r#"{"id":"812","initial_index":6}"#))
    );
    // Right after showing, it checks what Holyrics really put on screen.
    assert_eq!(after_clear[3].0, "GetCurrentPresentation");
    assert_eq!(
        after_clear[4],
        &("ActionGoToIndex".to_string(), json(r#"{"index":7}"#))
    );
}

#[tokio::test]
async fn holyrics_without_a_title_slide_is_learned_and_corrected_at_once() {
    // This Holyrics shows the lyrics straight away: its slide 0 is Verso 1.
    let (connection, log) = server(|request| match holyrics_action(&request.target).as_str() {
        "GetCurrentPresentation" => Response::json(
            200,
            r#"{"status":"ok","data":{"id":"x","name":"Way Maker","song_id":"812","slide_number":1,
                "slides":[{"number":1,"text":"a","slide_description":"Verso 1"},
                          {"number":2,"text":"b","slide_description":"Verso 1"}]}}"#,
        ),
        "GetLyrics" => Response::json(200, fixture("holyrics/GetLyrics.json")),
        _ => Response::json(200, r#"{"status":"ok","data":null}"#),
    })
    .await;
    let holyrics = client(LyricsSoftware::Holyrics, connection);
    // Before seeing it, the title slide is assumed and listed.
    assert!(holyrics.structure("812").await.unwrap().slides[0].title);
    // "Verso 1" is our 1: sent as 1 assuming a title slide, then corrected.
    holyrics
        .send(&LyricsCommand::Section {
            presentation_id: "812".into(),
            group_label: "Verso 1".into(),
            index: 1,
        })
        .await
        .unwrap();
    holyrics
        .send(&LyricsCommand::Step {
            presentation_id: "812".into(),
            index: Some(2),
        })
        .await
        .unwrap();
    // The title slide, now known to be absent, blanks instead of showing
    // another slide.
    holyrics
        .send(&LyricsCommand::Slide {
            presentation_id: "812".into(),
            index: 0,
        })
        .await
        .unwrap();
    let sent: Vec<(String, serde_json::Value)> = log
        .lock()
        .unwrap()
        .iter()
        .map(|request| (holyrics_action(&request.target), json(&request.body)))
        .filter(|(action, _)| action != "GetLyrics" && action != "GetSlideDescriptions")
        .collect();
    assert_eq!(sent[0], ("ShowLyrics".to_string(), json(r#"{"id":"812","initial_index":1}"#)));
    assert_eq!(sent[1].0, "GetCurrentPresentation");
    assert_eq!(sent[2], ("ActionGoToIndex".to_string(), json(r#"{"index":0}"#)));
    assert_eq!(sent[3], ("ActionGoToIndex".to_string(), json(r#"{"index":1}"#)));
    assert_eq!(sent[4], ("SetF10".to_string(), json(r#"{"enable":true}"#)));
    // And the editor no longer lists a title slide.
    assert!(!holyrics.structure("812").await.unwrap().slides.iter().any(|slide| slide.title));
}

#[tokio::test]
async fn holyrics_recognizes_a_title_with_extra_text_and_corrects_the_indexes() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let (connection, log) = server(move |request| match holyrics_action(&request.target).as_str() {
        "GetLyrics" => Response::json(200, r#"{"status":"ok","data":{"id":"812","title":"Song","slides":[{"text":"First lyric","slide_description":"Verso 1"},{"text":"Chorus lyric","slide_description":"Coro 1"}],"order":"1,2"}}"#),
        "GetCurrentPresentation" if counter.fetch_add(1, Ordering::SeqCst) == 0 => Response::json(
            200, r#"{"status":"ok","data":{"song_id":"812","name":"Song","slides":[{"text":"First lyric","slide_description":"Verso 1"},{"text":"Chorus lyric","slide_description":"Coro 1"}]}}"#,
        ),
        "GetCurrentPresentation" => Response::json(
            200, r#"{"status":"ok","data":{"song_id":"812","name":"Song","slides":[{"text":"Song\nArtist","slide_description":""},{"text":"First lyric","slide_description":"Verso 1"},{"text":"Chorus lyric","slide_description":"Coro 1"}]}}"#,
        ),
        _ => Response::json(200, r#"{"status":"ok","data":null}"#),
    }).await;
    let holyrics = client(LyricsSoftware::Holyrics, connection);
    holyrics.structure("812").await.unwrap();
    let verse = LyricsCommand::Section { presentation_id: "812".into(), group_label: "Verso 1".into(), index: 1 };
    holyrics.send(&verse).await.unwrap();
    holyrics.send(&verse).await.unwrap();
    holyrics.send(&LyricsCommand::Section { presentation_id: "812".into(), group_label: "Coro 1".into(), index: 2 }).await.unwrap();
    let sent: Vec<(String, serde_json::Value)> = log.lock().unwrap().iter()
        .map(|request| (holyrics_action(&request.target), json(&request.body)))
        .filter(|(action, _)| action == "ShowLyrics" || action == "ActionGoToIndex")
        .collect();
    assert_eq!(sent, vec![
        ("ShowLyrics".into(), json(r#"{"id":"812","initial_index":1}"#)),
        ("ActionGoToIndex".into(), json(r#"{"index":0}"#)),
        ("ShowLyrics".into(), json(r#"{"id":"812","initial_index":0}"#)),
        ("ActionGoToIndex".into(), json(r#"{"index":1}"#)),
        ("ShowLyrics".into(), json(r#"{"id":"812","initial_index":2}"#)),
    ]);
}

#[tokio::test]
async fn holyrics_reports_missing_permissions_and_a_bad_token() {
    let (connection, _) = server(|request| match holyrics_action(&request.target).as_str() {
        "GetTokenInfo" => Response::json(200, fixture("holyrics/GetTokenInfo.json")),
        "CheckPermissions" => Response::json(200, fixture("holyrics/CheckPermissions_missing.json")),
        _ => Response::json(200, r#"{"status":"ok","data":[]}"#),
    })
    .await;
    let error = client(LyricsSoftware::Holyrics, connection).probe().await.unwrap_err();
    assert_eq!(
        error,
        LyricsError::Unauthorized {
            missing: vec!["ActionGoToIndex".into(), "SetF8".into()]
        }
    );

    let (connection, _) =
        server(|_| Response::json(200, fixture("holyrics/invalid_token.json"))).await;
    let error = client(LyricsSoftware::Holyrics, connection).probe().await.unwrap_err();
    assert_eq!(error, LyricsError::Unauthorized { missing: vec![] });
}

#[tokio::test]
async fn a_silent_program_times_out_within_a_second_and_a_closed_port_is_unreachable() {
    let (connection, _) =
        server(|_| Response::delayed(204, "", Duration::from_secs(3))).await;
    let started = Instant::now();
    let error = client(LyricsSoftware::FreeShow, connection)
        .send(&LyricsCommand::Clear)
        .await
        .unwrap_err();
    assert_eq!(error, LyricsError::Timeout);
    assert!(started.elapsed() <= Duration::from_secs(1), "{:?}", started.elapsed());

    // A port nobody listens on.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let error = client(
        LyricsSoftware::ProPresenter,
        Connection {
            host: "127.0.0.1".into(),
            port,
            token: None,
        },
    )
    .send(&LyricsCommand::Clear)
    .await
    .unwrap_err();
    assert!(matches!(error, LyricsError::Unreachable { .. }), "{error:?}");
}

#[tokio::test]
async fn freeshow_clear_takes_text_and_background_and_clear_text_only_the_text() {
    let (connection, log) = server(|_| Response::json(204, "")).await;
    let fs = client(LyricsSoftware::FreeShow, connection);
    fs.send(&LyricsCommand::ClearText).await.unwrap();
    fs.send(&LyricsCommand::Clear).await.unwrap();
    let actions: Vec<String> = log
        .lock()
        .unwrap()
        .iter()
        .map(|request| json(&request.body)["action"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(actions, vec!["clear_slide", "clear_slide", "clear_background"]);
}

#[tokio::test]
async fn propresenter_clear_takes_the_media_layer_too_and_clear_text_does_not() {
    let (connection, log) = server(|_| Response::json(200, "{}")).await;
    let pp = client(LyricsSoftware::ProPresenter, connection);
    pp.send(&LyricsCommand::ClearText).await.unwrap();
    pp.send(&LyricsCommand::Clear).await.unwrap();
    let targets: Vec<String> = log.lock().unwrap().iter().map(|request| request.target.clone()).collect();
    assert_eq!(
        targets,
        vec!["/v1/clear/layer/slide", "/v1/clear/layer/slide", "/v1/clear/layer/media"]
    );
}

#[tokio::test]
async fn holyrics_clear_text_is_f9_lifted_before_the_next_lyrics_and_f8_without_permission() {
    // Allowed: F9 on, then lifted before showing the next section.
    let (connection, log) = server(|_| Response::json(200, r#"{"status":"ok","data":null}"#)).await;
    let holyrics = client(LyricsSoftware::Holyrics, connection);
    holyrics.send(&LyricsCommand::ClearText).await.unwrap();
    holyrics
        .send(&LyricsCommand::Section {
            presentation_id: "812".into(),
            group_label: "Coro".into(),
            index: 4,
        })
        .await
        .unwrap();
    let sent: Vec<(String, serde_json::Value)> = log
        .lock()
        .unwrap()
        .iter()
        .map(|request| (holyrics_action(&request.target), json(&request.body)))
        .collect();
    assert_eq!(sent[0], ("SetF9".to_string(), json(r#"{"enable":true}"#)));
    assert_eq!(sent[1], ("SetF9".to_string(), json(r#"{"enable":false}"#)));
    assert_eq!(sent[2].0, "ShowLyrics");

    // A token without SetF9: the whole screen is cleared (F10, black).
    let (connection, log) = server(|request| match holyrics_action(&request.target).as_str() {
        "SetF9" => Response::json(200, r#"{"status":"error","error":"unauthorized action"}"#),
        _ => Response::json(200, r#"{"status":"ok","data":null}"#),
    })
    .await;
    let holyrics = client(LyricsSoftware::Holyrics, connection);
    holyrics.send(&LyricsCommand::ClearText).await.unwrap();
    let actions: Vec<String> = log.lock().unwrap().iter().map(|request| holyrics_action(&request.target)).collect();
    assert_eq!(actions, vec!["SetF9", "SetF10"]);

    // A token made before (no SetF9, no SetF10): F8 as LibreTracks did, and
    // it is lifted before the next lyrics.
    let (connection, log) = server(|request| match holyrics_action(&request.target).as_str() {
        "SetF9" | "SetF10" => Response::json(200, r#"{"status":"error","error":"unauthorized action"}"#),
        _ => Response::json(200, r#"{"status":"ok","data":null}"#),
    })
    .await;
    let holyrics = client(LyricsSoftware::Holyrics, connection);
    holyrics.send(&LyricsCommand::Clear).await.unwrap();
    holyrics.send(&LyricsCommand::Step { presentation_id: "812".into(), index: Some(2) }).await.unwrap();
    let actions: Vec<(String, serde_json::Value)> = log
        .lock()
        .unwrap()
        .iter()
        .map(|request| (holyrics_action(&request.target), json(&request.body)))
        .collect();
    assert_eq!(actions[0].0, "SetF10");
    assert_eq!(actions[1], ("SetF8".to_string(), json(r#"{"enable":true}"#)));
    assert_eq!(actions[2], ("SetF8".to_string(), json(r#"{"enable":false}"#)));
    assert_eq!(actions[3].0, "ActionGoToIndex");
}

/// A FreeShow that lists a show only some requests after it was made.
async fn freeshow_with(existing: &'static [&'static str], lists: bool) -> (Connection, Log) {
    let made: Arc<Mutex<Option<(String, u32)>>> = Arc::default();
    server(move |request| {
        let body = json(&String::from_utf8_lossy(&request.body));
        let mut made = made.lock().unwrap();
        match body["action"].as_str().unwrap() {
            "create_show" => {
                *made = Some((body["name"].as_str().unwrap().to_string(), 0));
                Response::json(204, "")
            }
            "get_shows" => {
                let mut shows = serde_json::Map::new();
                for name in existing {
                    shows.insert(format!("old-{name}"), serde_json::json!({ "name": name }));
                }
                if let Some((name, asked)) = made.as_mut() {
                    *asked += 1;
                    if lists && *asked > 2 {
                        shows.insert("new".into(), serde_json::json!({ "name": name }));
                    }
                }
                Response::json(200, serde_json::json!({ "data": shows }).to_string())
            }
            _ => Response::json(404, ""),
        }
    })
    .await
}

#[tokio::test]
async fn freeshow_makes_a_show_and_finds_it_without_touching_the_others() {
    let (connection, log) = freeshow_with(&["Way Maker", "way maker (libretracks)"], true).await;
    let fs = client(LyricsSoftware::FreeShow, connection);
    let made = fs.create_presentation("Way Maker", "[Verso]\nuno\n").await.unwrap();
    assert_eq!((made.id.as_str(), made.name.as_str()), ("new", "Way Maker (LibreTracks 2)"));
    let orders: Vec<serde_json::Value> = log
        .lock()
        .unwrap()
        .iter()
        .map(|request| json(&request.body))
        .filter(|body| body["action"] != "get_shows")
        .collect();
    assert_eq!(
        orders,
        [serde_json::json!({
            "action": "create_show",
            "name": "Way Maker (LibreTracks 2)",
            "text": "[Verso]\nuno\n",
            "overwrite": false,
        })]
    );
}

#[tokio::test]
async fn a_show_that_never_appears_is_a_timeout_and_the_others_cannot_be_made() {
    let (connection, _) = freeshow_with(&[], false).await;
    let error = client(LyricsSoftware::FreeShow, connection.clone())
        .create_presentation("Oceans", "uno")
        .await
        .unwrap_err();
    assert_eq!(error, LyricsError::Timeout);
    for software in [LyricsSoftware::Holyrics, LyricsSoftware::OpenLp, LyricsSoftware::ProPresenter] {
        assert!(client(software, connection.clone()).create_presentation("a", "b").await.is_err());
    }
}
