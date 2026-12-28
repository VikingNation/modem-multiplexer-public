"use strict";
const { invoke } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);

function say(text, warn) {
  $("message").hidden = !text;
  $("message").textContent = text || "";
  $("message").className = warn ? "warn" : "";
}

async function connect() {
  $("go").disabled = true;
  say(`Connecting to ${$("address").value.trim()}…`);
  try {
    await invoke("connect", { address: $("address").value }); // the window now opens the multiplexer
  } catch (why) {
    say(String(why), true);
    $("go").textContent = "Try again";
  }
  $("go").disabled = false;
}

$("form").addEventListener("submit", (e) => { e.preventDefault(); connect(); });
$("address").addEventListener("input", () => { $("go").textContent = "Connect"; });

invoke("start_info").then((s) => {
  $("address").value = s.address;
  if (s.message) { say(s.message, true); $("go").textContent = "Try again"; }
  if (s.connect_now) connect();
});
