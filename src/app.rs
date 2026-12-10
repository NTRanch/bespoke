//! The MCP Apps surface (SEP-1865, `io.modelcontextprotocol/ui`).
//!
//! One read-only App: the fleet census dashboard — the direct
//! twin of the gunsmith pilot surface, built from the same
//! pattern on the NTRanch side of Bloch's line. The server
//! advertises the Apps extension in its capabilities, declares
//! the dashboard as an ordinary `ui://` resource carrying the
//! Apps MIME type, and links it from `fleet_census` via the
//! tool's `_meta.ui.resourceUri`. The HTML is a single
//! self-contained file (no external origins — the resource's
//! `_meta.ui.csp` allows none) rendered from a live census
//! snapshot taken at read time; when a host's bridge answers,
//! the page can refresh itself by calling `fleet_census`
//! through the host.
//!
//! Graceful degradation is structural, not a fallback path:
//! `fleet_census` keeps returning the complete census as its
//! ordinary text result whether or not the client declared the
//! extension. The App is an enhancement for hosts that render
//! it, never the only path to the data.
//!
//! Bloch law: this surface exists only on bespoke itself, in
//! the NTRanch tree; its census covers NTRanch members and the
//! NSFW-side skill corpus, and nothing here is rendered into
//! any Qompass-side surface.

use rmcp::model::{MetaObject, Resource};
use serde_json::{Map, Value, json};

use crate::Config;
use crate::ops::{self, Failure};

/// The Apps extension identifier (SEP-1865).
pub const UI_EXTENSION_ID: &str = "io.modelcontextprotocol/ui";

/// The one Apps resource this server serves.
pub const DASHBOARD_URI: &str = "ui://bespoke/census-dashboard";

/// The Apps profile MIME type the dashboard is served as.
pub const APP_MIME_TYPE: &str = "text/html;profile=mcp-app";

/// The settings object advertised for the extension: the MIME
/// types this server can serve as Apps.
pub fn extension_settings() -> Map<String, Value> {
    let mut settings = Map::new();
    settings.insert(
        "mimeTypes".to_string(),
        json!(["text/html;profile=mcp-app"]),
    );
    settings
}

/// The resource-level `_meta` for the dashboard: the Apps `ui`
/// object. The page is fully self-contained, so the CSP allows
/// no external origins of any kind and no host permissions are
/// requested.
pub fn resource_ui_meta() -> MetaObject {
    let mut meta = MetaObject::new();
    meta.insert(
        "ui".to_string(),
        json!({
            "csp": {
                "connectDomains": [],
                "resourceDomains": [],
                "frameDomains": [],
                "baseUriDomains": [],
            },
            "permissions": {},
        }),
    );
    meta
}

/// The tool-level `_meta` linking a tool to its App resource.
pub fn tool_ui_meta() -> MetaObject {
    let mut meta = MetaObject::new();
    meta.insert("ui".to_string(), json!({"resourceUri": DASHBOARD_URI}));
    meta
}

/// The dashboard as a listable resource.
pub fn dashboard_resource() -> Resource {
    let mut resource = Resource::new(DASHBOARD_URI, "census-dashboard");
    resource.title = Some("Fleet census dashboard".to_string());
    resource.description = Some(
        "Bespoke's NTRanch fleet census rendered as an MCP App: every member with its \
         install state and card state, card-state counts, skill-census counts, and the \
         drift roll (disagreements displayed, never suppressed). The same census is \
         available as ordinary text from the fleet_census tool."
            .to_string(),
    );
    resource.mime_type = Some(APP_MIME_TYPE.to_string());
    resource.meta = Some(resource_ui_meta());
    resource
}

/// Render the dashboard HTML from a live census + drift +
/// skill-census snapshot (file-level drift; `live: false` —
/// the App never spawns member sessions on a resource read).
pub fn render_dashboard(cfg: &Config) -> Result<String, Failure> {
    let census = ops::fleet_census(cfg)?;
    let drift = ops::drift_report(cfg, &json!({"live": false}))?;
    let skills = ops::skill_census(cfg)?;
    let payload = json!({
        "census": census,
        "drift": drift,
        "skills": skills,
        "generated_by": "bespoke census-dashboard (MCP Apps)",
    });
    Ok(embed_payload(&payload))
}

/// Embed a JSON payload in the page. The payload rides in a
/// `application/json` script block; `<` is escaped so a member
/// name or reason string can never close the block early.
fn embed_payload(payload: &Value) -> String {
    let raw = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    let safe = raw.replace('<', "\\u003c");
    PAGE.replace("__CENSUS_PAYLOAD__", &safe)
}

const PAGE: &str = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Bespoke — fleet census</title>
<style>
  body { font-family: system-ui, sans-serif; margin: 1rem; color: #1a1a1a; }
  h1 { font-size: 1.15rem; margin: 0 0 .25rem; }
  .sub { color: #555; font-size: .85rem; margin-bottom: .75rem; }
  .chips { display: flex; flex-wrap: wrap; gap: .4rem; margin-bottom: .9rem; }
  .chip { border: 1px solid #bbb; border-radius: 999px; padding: .15rem .6rem; font-size: .8rem; }
  table { border-collapse: collapse; width: 100%; font-size: .85rem; }
  th, td { border-bottom: 1px solid #ddd; text-align: left; padding: .3rem .45rem; vertical-align: top; }
  .state-present, .state-agreeing { color: #146c2e; }
  .state-disagreeing, .state-malformed, .state-missing { color: #b3261e; }
  .state-stale-suspect { color: #9a6a00; }
  .reasons { color: #666; font-size: .78rem; }
  h2 { font-size: 1rem; margin: 1.1rem 0 .4rem; }
  .drift li { margin-bottom: .25rem; font-size: .85rem; }
  .empty { color: #146c2e; font-size: .85rem; }
</style>
</head>
<body>
<h1>Fleet census</h1>
<div class="sub" id="sub">Loading census…</div>
<div class="chips" id="chips"></div>
<table>
  <thead><tr><th>Member</th><th>Install</th><th>Card</th><th>Version</th><th>Tools</th></tr></thead>
  <tbody id="members"></tbody>
</table>
<h2>Drift — disagreements, displayed</h2>
<div id="drift"></div>
<script type="application/json" id="census-data">__CENSUS_PAYLOAD__</script>
<script>
"use strict";
function esc(s) {
  return String(s == null ? "" : s).replace(/[&<>"']/g, function (c) {
    return {"&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;"}[c];
  });
}
function render(payload) {
  var census = payload.census || {};
  document.getElementById("sub").textContent =
    census.member_count + " members · roster " +
    (census.roster_found ? "found" : "NOT FOUND") + " · " + (census.opt_root || "");
  var chips = document.getElementById("chips");
  chips.innerHTML = "";
  var states = census.card_states || {};
  Object.keys(states).sort().forEach(function (k) {
    var span = document.createElement("span");
    span.className = "chip";
    span.textContent = k + ": " + states[k];
    chips.appendChild(span);
  });
  var skills = payload.skills || {};
  if (skills.skill_count != null) {
    var span = document.createElement("span");
    span.className = "chip";
    span.textContent = "skills: " + skills.skill_count +
      " (" + (skills.malformed_count || 0) + " malformed)";
    chips.appendChild(span);
  }
  var tbody = document.getElementById("members");
  tbody.innerHTML = "";
  (census.members || []).forEach(function (m) {
    var card = m.card || {};
    var reasons = card.reasons || [];
    var tr = document.createElement("tr");
    tr.innerHTML =
      "<td>" + esc(m.name) +
        (reasons.length ? '<div class="reasons">' + esc(reasons.join("; ")) + "</div>" : "") +
      "</td><td>" + esc(m.install_state) + "</td>" +
      '<td class="state-' + esc(card.state) + '">' + esc(card.state) + "</td>" +
      "<td>" + esc(card.version || "") + "</td>" +
      "<td>" + (card.declared_tools == null ? "" : esc(card.declared_tools)) + "</td>";
    tbody.appendChild(tr);
  });
  var drift = payload.drift || {};
  var box = document.getElementById("drift");
  var entries = drift.entries || [];
  if (!entries.length) {
    box.innerHTML = '<div class="empty">No disagreements on file.</div>';
  } else {
    var ul = document.createElement("ul");
    ul.className = "drift";
    entries.forEach(function (e) {
      var li = document.createElement("li");
      li.textContent = "[" + (e.kind || "?") + "] " + (e.member || "") + " — " + (e.detail || "");
      ul.appendChild(li);
    });
    box.innerHTML = "";
    box.appendChild(ul);
  }
}
var initial = JSON.parse(document.getElementById("census-data").textContent);
render(initial);
// MCP Apps bridge (SEP-1865): when a host renders this page, it
// answers ui/initialize over postMessage; the app may then ask
// the host to call fleet_census and push the fresh result back
// as ui/notifications/tool-result. If no host answers, the
// embedded snapshot above stands — degradation is the default.
(function () {
  if (window.parent === window) return;
  var nextId = 1;
  var pending = {};
  window.addEventListener("message", function (ev) {
    var msg = ev.data;
    if (!msg || msg.jsonrpc !== "2.0") return;
    if (msg.id != null && pending[msg.id]) {
      var done = pending[msg.id];
      delete pending[msg.id];
      done(msg.result);
    } else if (msg.method === "ui/notifications/tool-result") {
      var content = (msg.params && msg.params.content) || [];
      for (var i = 0; i < content.length; i++) {
        if (content[i].type === "text") {
          try {
            render({census: JSON.parse(content[i].text), drift: initial.drift, skills: initial.skills});
          } catch (e) { /* keep the embedded snapshot */ }
        }
      }
    }
  });
  function send(method, params) {
    return new Promise(function (resolve) {
      var id = nextId++;
      pending[id] = resolve;
      window.parent.postMessage({jsonrpc: "2.0", id: id, method: method, params: params}, "*");
    });
  }
  send("ui/initialize", {
    protocolVersion: "2026-01-26",
    appInfo: {name: "bespoke-census-dashboard", version: "1"},
    appCapabilities: {}
  }).then(function () {
    return send("tools/call", {name: "fleet_census", arguments: {}});
  }).then(function (result) {
    var content = (result && result.content) || [];
    for (var i = 0; i < content.length; i++) {
      if (content[i].type === "text") {
        try {
          render({census: JSON.parse(content[i].text), drift: initial.drift, skills: initial.skills});
        } catch (e) { /* keep the embedded snapshot */ }
      }
    }
  }).catch(function () { /* embedded snapshot stands */ });
})();
</script>
</body>
</html>
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_cannot_close_the_script_block() {
        let payload = json!({"x": "</script><script>alert(1)</script>"});
        let page = embed_payload(&payload);
        // The only literal closing script tags are the template's own two.
        assert_eq!(page.matches("</script>").count(), 2);
        assert!(page.contains("\\u003c/script>"));
    }

    #[test]
    fn dashboard_resource_carries_the_apps_shape() {
        let resource = dashboard_resource();
        assert_eq!(resource.uri, DASHBOARD_URI);
        assert_eq!(resource.mime_type.as_deref(), Some(APP_MIME_TYPE));
        let meta = resource.meta.expect("resource _meta");
        let ui = meta.get("ui").expect("ui object");
        assert_eq!(ui["csp"]["connectDomains"], json!([]));
        assert_eq!(ui["csp"]["resourceDomains"], json!([]));
    }

    #[test]
    fn extension_settings_name_the_apps_mime_type() {
        let settings = extension_settings();
        assert_eq!(settings["mimeTypes"], json!([APP_MIME_TYPE]));
    }
}
