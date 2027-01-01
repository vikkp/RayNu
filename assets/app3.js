// Wave 14+ console modules (ADR-029).
(function () {
  var R = window.__raynu; if (!R) return;
  window.__raynu_app3 = true;

  var host = document.querySelector('.pg[data-pg="activity"]') || document.querySelector('.pg[data-pg="overview"]');
  if (!host) return;
  var panel = document.createElement("div");
  panel.className = "panel";
  panel.id = "e14-metrics";
  panel.innerHTML = "<h3>Metrics &amp; Prometheus</h3><p class=note id=e14-st>Metrics: not loaded</p><div style=\"overflow:auto\"><table id=e14-tbl style=\"width:100%;border-collapse:collapse;font-size:12px\"><thead><tr><th>Guest</th><th>State</th><th>vCPUs</th><th>RAM</th><th>Disk R/W</th><th>Net TX/RX</th><th>CPU run/throttled</th></tr></thead><tbody></tbody></table></div><div class=toolbar><button class=pri id=e14-fetch type=button>Fetch /metrics</button></div><pre id=e14-prom style=\"max-height:12rem;overflow:auto;white-space:pre-wrap;font-size:11px\"></pre><label class=note>prometheus.yml<textarea id=e14-yml readonly rows=9 style=\"width:100%;font-family:var(--mono);font-size:11px\"></textarea></label>";
  host.appendChild(panel);

  function vis() {
    var pg = panel.closest(".pg");
    return pg && pg.classList.contains("on");
  }
  function tok() { return R.auth ? R.auth() : ""; }
  function yml() {
    var hostName = location.host || "raynu-v.lab:8443";
    return "# Prefer bearer_token_file with the operator session token.\nscrape_configs:\n  - job_name: raynu\n    scheme: https\n    metrics_path: /metrics\n    bearer_token: \"<operator-session-token>\"\n    static_configs:\n      - targets: ['" + hostName + "']\n";
  }
  function bytes(n) {
    n = Number(n) || 0;
    if (n >= 1048576) return (n / 1048576).toFixed(1) + " MiB";
    if (n >= 1024) return (n / 1024).toFixed(1) + " KiB";
    return n + " B";
  }
  function offOf(vm) {
    var m = String(vm.boot || "").match(/\/disk\/(\d+)\//);
    if (m) return m[1];
    if (vm.act === "ISO") return "";
    return vm.id === 1 ? "0" : "";
  }
  function paint(j, cat) {
    var names = {}, ram = {}, cpu = {};
    ((cat && cat.guests) || []).forEach(function (vm) {
      var off = offOf(vm);
      if (!off) return;
      names[off] = vm.display_name || vm.name || ("disk-" + off);
      ram[off] = vm.ram_mib || 0;
    });
    ((cat && cat.cpu) || []).forEach(function (row) { cpu[String(row.off)] = row.n; });
    var tb = panel.querySelector("#e14-tbl tbody");
    tb.innerHTML = "";
    (j.guests || []).forEach(function (g) {
      var live = g.live || {};
      var tot = g.total || {};
      var off = String(g.off);
      var tr = document.createElement("tr");
      tr.innerHTML = "<td></td><td></td><td></td><td></td><td></td><td></td><td></td>";
      var c = tr.children;
      c[0].textContent = names[off] || ("disk-" + off);
      c[1].textContent = g.running ? "running" : "stopped";
      c[2].textContent = String(cpu[off] || 1);
      c[3].textContent = ((live.ram_mib || tot.ram_mib || ram[off] || 0) + " MiB");
      c[4].textContent = bytes(tot.disk_rd_bytes) + " / " + bytes(tot.disk_wr_bytes);
      c[5].textContent = bytes(tot.net_tx_bytes) + " / " + bytes(tot.net_rx_bytes);
      c[6].textContent = (tot.run_ms || 0) + " / " + (tot.cpu_throttled_ms || 0) + " ms";
      tb.appendChild(tr);
    });
    document.getElementById("e14-st").textContent = "Guests " + ((j.guests || []).length) + " · uptime " + (j.host_uptime_s || 0) + " s";
    document.getElementById("e14-yml").value = yml();
  }
  function clearPanel() {
    panel.querySelector("#e14-tbl tbody").innerHTML = "";
    document.getElementById("e14-prom").textContent = "";
    document.getElementById("e14-st").textContent = "Metrics: sign in";
    document.getElementById("e14-yml").value = yml();
  }
  var t0 = 0;
  function load(force) {
    if (R.getAuth && R.getAuth() === false) return;
    if (R.isUp && R.isUp()) return;
    if (!force && !vis()) return;
    var n = Date.now();
    if (!force && n - t0 < 4000) return;
    t0 = n;
    var h = { Authorization: tok(), "X-Raynu-Idle": "1", Accept: "application/json" };
    Promise.all([
      fetch("/perc/metering", { headers: h }).then(function (r) { return r.ok ? r.json() : 0; }),
      fetch("/perc/guests", { headers: h }).then(function (r) { return r.ok ? r.json() : 0; })
    ]).then(function (pair) { if (pair[0]) paint(pair[0], pair[1]); }).catch(function () {});
  }
  document.getElementById("e14-fetch").onclick = function () {
    fetch("/metrics", { headers: { Authorization: tok(), Accept: "text/plain" } })
      .then(function (r) { return r.text().then(function (t) { return { ok: r.ok, status: r.status, t: t }; }); })
      .then(function (x) {
        document.getElementById("e14-prom").textContent = x.ok ? x.t : ("metrics refused (" + x.status + ")");
        document.getElementById("e14-yml").value = yml();
        if (R.setS) R.setS(x.ok ? "Metrics fetched" : ("Metrics refused (" + x.status + ")"));
      })
      .catch(function () { if (R.setS) R.setS("Metrics dropped"); });
  };
  var lastAuth = R.getAuth ? R.getAuth() : null;
  var prevAuth = R.onAuth;
  R.onAuth = function (ok) {
    if (prevAuth) prevAuth(ok);
    var becameTrue = ok === true && lastAuth !== true;
    var becameFalse = ok === false && lastAuth !== false;
    lastAuth = ok;
    if (becameFalse) clearPanel();
    else if (becameTrue) load(1);
  };
  document.getElementById("e14-yml").value = yml();
  setInterval(function () { load(0); }, 2000);
  if (!R.getAuth || R.getAuth() !== false) load(1);
})();
