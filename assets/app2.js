// Sentinel for future Wave 12-14 console modules (ADR-029).
(function () {
  var R = window.__raynu; if (!R) return;
  window.__raynu_app2 = true;
  if (!R.api) return;

  function offOf(vm) {
    var m = String(vm.boot || "").match(/\/disk\/(\d+)\//);
    if (m) return m[1];
    if (vm.act === "ISO") return "";
    return vm.id === 1 ? "0" : "";
  }

  function customOf(vm) {
    var n = vm && vm.display_name;
    return (typeof n === "string" && n) ? n : "";
  }

  function paintNav(b) {
    var nav = document.getElementById("nav-vms");
    if (!nav) return;
    var vms = ((b && b.guests) || []).filter(function (vm) { return vm.act !== "ISO"; });
    var buttons = nav.querySelectorAll("button");
    vms.forEach(function (vm, i) {
      var name = customOf(vm);
      if (!name || !buttons[i]) return;
      var label = buttons[i].querySelector("span:last-child");
      if (label) label.textContent = name;
      buttons[i].title = name;
    });
  }

  function rename(vm) {
    var off = offOf(vm);
    if (off === "") return;
    var cur = customOf(vm);
    var next = window.prompt("Guest name (1-22 characters, empty clears)", cur);
    if (next === null) return;
    next = String(next).trim();
    R.api("POST", "/perc/guests/name", JSON.stringify({ off: Number(off), name: next })).then(function (res) {
      if (R.setS) {
        R.setS(res.ok ? (next ? "Name saved" : "Name cleared") : ("Rename refused (" + res.status + ")"));
      }
      if (R.loadSpare) R.loadSpare();
    }).catch(function () { if (R.setS) R.setS("Rename dropped"); });
  }

  function paintGuests(b) {
    var box = document.getElementById("spare-list");
    if (!box) return;
    var vms = (b && b.guests) || [];
    var rows = box.querySelectorAll(":scope > .row");
    vms.forEach(function (vm, i) {
      var row = rows[i];
      if (!row || vm.act === "ISO") return;
      var name = customOf(vm);
      var meta = row.querySelector(".meta");
      if (meta) {
        if (!Object.prototype.hasOwnProperty.call(meta.dataset, "base")) {
          meta.dataset.base = meta.textContent || "";
        }
        meta.textContent = name ? (name + " · " + meta.dataset.base) : meta.dataset.base;
      }
      var acts = row.querySelector(".acts");
      if (!acts || acts.querySelector("[data-rename]")) return;
      var btn = document.createElement("button");
      btn.type = "button";
      btn.className = "ghost name-btn";
      btn.setAttribute("data-rename", "1");
      btn.textContent = "Rename";
      btn.addEventListener("click", function () { rename(vm); });
      acts.appendChild(btn);
    });
  }

  function decorate(b) {
    paintNav(b);
    paintGuests(b);
  }

  var prev = R.onSpare;
  R.onSpare = function (b) {
    if (prev) prev(b);
    decorate(b);
  };
  if (R.getSpare && R.getSpare()) decorate(R.getSpare());
})();

// E10: sessions, lockout and TOTP.
(function () {
  var R = window.__raynu;
  if (!R) return;

  var $ = function (id) { return document.getElementById(id); };
  var mk = function (tag, parent, props, text) {
    var el = Object.assign(document.createElement(tag), props);
    if (text) el.textContent = text;
    if (parent) parent.appendChild(el);
    return el;
  };
  var fld = function (p, label, props) { return mk("input", mk("label", p, null, label), props); };
  var btn = function (p, text, fn, cls) {
    return mk("button", p, { type: "button", className: cls || "ghost", onclick: fn }, text);
  };
  var row = function (p, cls) { return mk("div", p, { className: cls || "toolbar" }); };
  var otp = function (p, label, id) {
    var el = fld(p, label, { id: id, className: "e10-otp" });
    el.setAttribute("inputmode", "numeric");
    el.setAttribute("maxlength", "6");
    el.setAttribute("autocomplete", "one-time-code");
    return el;
  };
  var enter = function (el, fn) {
    el.addEventListener("keydown", function (e) {
      if (e.key === "Enter") { e.preventDefault(); fn(); }
    });
  };
  var val = function (el) { return el.value.trim(); };
  var body = function (r) { return r.json().then(function (j) { return j || {}; }, function () { return {}; }); };
  var why = {
    totp_required: "Enter your TOTP code",
    bad_totp: "TOTP code refused. Wait for the next code.",
    bad_code: "TOTP code refused",
    bad_password: "Password refused",
    bad_policy: "Idle 5–1440, max 15–10080, max ≥ idle",
    clock_unsynced: "Host clock not synced"
  };
  var lockMsg = function (s) { return "Locked — retry in " + (s || 0) + "s"; };
  var errMsg = function (st, j) { return st === 429 ? lockMsg(j.retry_after) : why[j.reason]; };

  var loginBar = $("login-bar");
  var goBtnEl = $("btn-login-go");
  var opBox = $("op-box");
  var opPass = $("op-pass");
  var barOtp, cardOtp, srcOtp, askOtp, held, wasLocked, busy;
  var seen = "", op = {}, paintSec = function () {};
  var authOk = R.getAuth ? R.getAuth() : null;
  var opSet = !!(R.getOp && R.getOp() && R.getOp().set);

  var showOtp = function () {
    [barOtp, cardOtp].forEach(function (el) {
      if (!el) return;
      el.parentNode.hidden = !(op.totp || askOtp);
      if (el.parentNode.hidden) el.value = "";
    });
  };
  var submitLogin = function () {
    srcOtp = barOtp;
    var nameEl = $("login-name");
    var passEl = $("login-pass");
    if (R.login) R.login(nameEl ? nameEl.value : "", passEl ? passEl.value : "");
  };

  if (loginBar && goBtnEl) {
    barOtp = otp(loginBar, "TOTP code", "login-otp");
    loginBar.insertBefore(barOtp.parentNode, goBtnEl);
    enter(barOtp, submitLogin);
    ["click", "keydown"].forEach(function (t) {
      loginBar.addEventListener(t, function () { srcOtp = barOtp; }, true);
    });
  }
  if (opPass) {
    cardOtp = otp(opPass.closest(".fgrid"), "TOTP code", "op-otp");
    enter(cardOtp, function () { $("btn-op-login").click(); });
    ["click", "keydown"].forEach(function (t) {
      opBox.addEventListener(t, function () { srcOtp = cardOtp; }, true);
    });
  }
  showOtp();

  // Hook postOp (webui.html) to add the code and read refusals.
  var rawFetch = window.fetch.bind(window);
  var lastAct = Date.now();
  ["pointerdown", "keydown"].forEach(function (t) {
    document.addEventListener(t, function () { lastAct = Date.now(); }, { capture: true, passive: true });
  });
  window.fetch = function (url, o) {
    // Polls from an unattended tab must not extend the session.
    if (typeof url === "string" && url.startsWith("/") && Date.now() - lastAct > 15000 &&
        String((o && o.method) || "GET").toUpperCase() === "GET") {
      var h = new Headers(o && o.headers);
      h.set("X-Raynu-Idle", "1");
      o = Object.assign({}, o, { headers: h });
    }
    if (url !== "/auth/login" || !o) return rawFetch(url, o);
    var el = srcOtp || barOtp;
    var code = el && !el.parentNode.hidden && val(el);
    if (code) o = Object.assign({}, o, { body: o.body + "\n" + code });
    return rawFetch(url, o).then(function (res) {
      var r0 = { json: res.json.bind(res) };
      res.json = function () {
        return body(r0).then(function (j) {
          if (res.ok) {
            askOtp = false;
            if (el) el.value = "";
            return j;
          }
          var m = errMsg(res.status, j);
          if (j.reason === "totp_required") { askOtp = true; showOtp(); }
          if (el && m && res.status === 401) { el.value = ""; el.focus(); }
          if (m) setTimeout(function () { R.setS(m); });
          return j;
        });
      };
      return res;
    });
  };

  if (opBox) {
    var sec = mk("div", opBox, { id: "e10-sec", hidden: true });
    var post = function (path, data, done, okMsg) {
      if (busy) return;
      busy = 1;
      R.api("POST", "/auth/" + path, data && JSON.stringify(data)).then(function (res) {
        return body(res).then(function (j) {
          if (!res.ok) {
            R.setS(errMsg(res.status, j) || "Refused (" + res.status + ")");
            return;
          }
          R.setS(okMsg);
          done(j);
          return rawFetch("/auth/operator").then(body).then(secOp);
        });
      }).catch(function () { R.setS("Request dropped"); }).then(function () { busy = 0; });
    };
    mk("h3", sec, null, "Sessions");
    var count = mk("p", sec, { className: "note", id: "e10-count" });
    var out = function (path, m) {
      return function () {
        post(path, null, function () {
          $("f-token").value = "";
          $("btn-save-token").click();
          R.setS(held = m);
          R.onAuth(false);
        }, m);
      };
    };
    var r1 = row(sec);
    btn(r1, "Sign out", out("logout", "Signed out"));
    btn(r1, "Sign out all", out("logout/all", "Signed out of all sessions"), "danger");
    mk("h4", sec, null, "Session timeout");
    var r2 = row(sec);
    var idle = fld(r2, "Idle min", { type: "number", min: 5, max: 1440, id: "e10-idle" });
    var max = fld(r2, "Max min", { type: "number", min: 15, max: 10080, id: "e10-max" });
    btn(r2, "Save policy", function () {
      post("session-policy",
        { idle_mins: parseInt(idle.value, 10), max_mins: parseInt(max.value, 10) },
        function () { seen = ""; }, "Session policy saved");
    });
    mk("h4", sec, null, "Two-Factor Auth (TOTP)");
    var off = row(sec), pend = mk("div", sec, { hidden: true }), on = mk("div", sec);
    var copyable = function (label, id) {
      var r = row(pend, "e10-copy");
      var el = fld(r, label, { readOnly: true, id: id, onfocus: function () { el.select(); } });
      btn(r, "Copy", function () {
        el.select();
        if (document.execCommand("copy")) R.setS(label + " copied");
      });
      return el;
    };
    var key = copyable("Secret", "e10-key"), uri = copyable("URI", "e10-uri");
    var r3 = row(pend), vcode = otp(r3, "Verification code", "e10-verify");
    var enroll = function (j) {
      key.value = j ? j.secret : "";
      uri.value = j ? j.uri : "";
      vcode.value = "";
      pend.hidden = !j;
      off.hidden = !!j || !!op.totp;
    };
    var flip = function (v) { op.totp = v; askOtp = 0; enroll(null); };
    btn(off, "Enable TOTP", function () {
      post("totp/enroll", null, function (j) { enroll(j); vcode.focus(); },
        "Add this secret to your app");
    }, "pri");
    var confirmOtp = function () {
      post("totp/confirm", { code: val(vcode) }, function () { flip(true); }, "TOTP enabled");
    };
    btn(r3, "Confirm TOTP", confirmOtp, "pri");
    btn(r3, "Cancel", function () { enroll(null); });
    enter(vcode, confirmOtp);
    mk("span", on, { className: "st run" }, "TOTP enabled");
    var r4 = row(on);
    var dpass = fld(r4, "Current password", { type: "password", maxLength: 64, id: "e10-pass" });
    var dcode = otp(r4, "TOTP code", "e10-off");
    var wipe = function () { dpass.value = dcode.value = ""; };
    var disable = function () {
      post("totp/disable", { password: dpass.value, code: val(dcode) },
        function () { wipe(); flip(false); }, "TOTP disabled");
    };
    btn(r4, "Disable TOTP", disable, "danger");
    enter(dcode, disable);
    paintSec = function () {
      sec.hidden = !(authOk === true && opSet);
      if (sec.hidden) { enroll(null); wipe(); seen = ""; return; }
      count.textContent = "Sessions: " + (op.sessions || 0) + " active · idle " + op.idle_mins + "m / max " + op.max_mins + "m";
      var k = op.idle_mins + "/" + op.max_mins;
      if (k !== seen) { seen = k; idle.value = op.idle_mins; max.value = op.max_mins; }
      off.hidden = !!op.totp || !pend.hidden;
      on.hidden = !op.totp;
    };
  }

  function secOp(j) {
    op = j || {};
    opSet = !!op.set;
    var s = $("status").textContent, shown = s.indexOf("Locked") === 0;
    if (op.locked && (shown || (!wasLocked && authOk === false))) R.setS(lockMsg(op.retry_after));
    else if (!op.locked && shown) R.setS("Lock ended. Sign in again.");
    wasLocked = !!op.locked;
    showOtp();
    paintSec();
  }

  var prevOp = R.onOp;
  R.onOp = function (j) {
    if (prevOp) prevOp(j);
    if (held && authOk === false) { R.setS(held); held = ""; }
    secOp(j);
  };
  var prevAuth = R.onAuth;
  R.onAuth = function (ok) {
    if (prevAuth) prevAuth(ok);
    authOk = !!ok;
    paintSec();
  };
  if (R.getOp && R.getOp()) R.onOp(R.getOp());
  if (R.getAuth && R.getAuth() !== null) R.onAuth(R.getAuth());
})();

// C16: disk and controller health from iDRAC Redfish.
(function () {
  var R = window.__raynu;
  if (!R || !R.api) return;

  function go(page) {
    if (R.show) R.show(page);
    else {
      var btn = document.querySelector('nav [data-go="' + page + '"]');
      if (btn) btn.click();
    }
  }

  var dhPage = document.querySelector('[data-pg="storage"]');
  var dhSum = document.getElementById("hw-sum");
  var dhLast = 0;
  var dhBusy = false;
  var dhFastUntil = 0;
  var dhSeen = "";
  var dhBadge, dhNote, dhMsg, dhBody, dhPoll, dhSetup;

  function el(tag, cls, text, parent) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined && text !== null) e.textContent = String(text);
    if (parent) parent.appendChild(e);
    return e;
  }
  function has(v) { return v !== null && v !== undefined && v !== ""; }
  function low(v) { return String(v || "").toLowerCase(); }
  function plural(n, one, many) { return n + " " + (n === 1 ? one : many); }

  var DH_HEALTH = { ok: ["OK", "ok"], warning: ["Warning", "wn"], critical: ["Critical", "bad"] };
  function dhPill(h) {
    var k = low(h);
    var m = Object.prototype.hasOwnProperty.call(DH_HEALTH, k) ? DH_HEALTH[k] : ["Unknown", "off"];
    return el("span", "dh-pill " + m[1], m[0]);
  }
  function dhBytes(b) {
    b = +b || 0;
    if (!b) return "—";
    if (b >= 1e12) return (b / 1e12).toFixed(2) + " TB";
    if (b >= 1e9) return (b / 1e9).toFixed(1) + " GB";
    return Math.round(b / 1e6) + " MB";
  }
  function dhFailed(r) {
    var s = low(r.raid_status);
    return low(r.health) === "critical" || ["failed", "offline", "blocked", "missing", "unusable"].indexOf(s) >= 0;
  }
  function dhRebuilding(r) {
    return low(r.raid_status).indexOf("rebuild") === 0 || low(r.op_name).indexOf("rebuild") === 0;
  }
  function dhLowLife(d) { return low(d.media_type) === "ssd" && has(d.life_left_pct) && d.life_left_pct <= 10; }
  function dhWarn(r) { return low(r.health) === "warning" || low(r.raid_status) === "degraded"; }

  function dhRollup(st) {
    var ctrls = st.controllers || [], vds = st.volumes || [], drs = st.drives || [];
    var all = ctrls.concat(vds, drs);
    var failed = all.filter(dhFailed).length;
    var pred = drs.filter(function (d) { return d.failure_predicted; }).length;
    var rebuild = vds.filter(dhRebuilding).length +
      drs.filter(function (d) { return dhRebuilding(d) || has(d.rebuild_pct); }).length;
    var degraded = vds.filter(function (v) { return !dhFailed(v) && !dhRebuilding(v) && dhWarn(v); }).length;
    var worn = drs.filter(dhLowLife).length;
    var warn = all.some(dhWarn);
    var parts = [];
    if (failed) parts.push(failed + " failed");
    if (pred) parts.push(plural(pred, "predicted failure", "predicted failures"));
    if (degraded) parts.push(plural(degraded, "VD degraded", "VDs degraded"));
    if (rebuild) parts.push(rebuild + " rebuilding");
    if (worn) parts.push(plural(worn, "SSD worn", "SSDs worn"));
    var cls = failed ? "bad" : (parts.length || warn) ? "wn" : "ok";
    var word = cls === "bad" ? "Critical" : cls === "wn" ? "Warning" : "OK";
    if (!all.length) { cls = "off"; word = "None"; }
    var counts = plural(vds.length, "VD", "VDs") + " · " + plural(drs.length, "drive", "drives");
    return { cls: cls, word: word, text: parts.length ? counts + " · " + parts.join(" · ") : counts };
  }

  function dhFallback(r) {
    var st = r.storage;
    if (r.configured === false) return ["iDRAC is not configured. Save the iDRAC address and login under Configure to see disk health.", "not configured"];
    if (!st) return ["This hypervisor build does not report disk health.", "unavailable"];
    if (st.ok) return null;
    if (st.err) return ["iDRAC storage telemetry is unavailable (" + st.err + "). Thermal and power readings are not affected.", "unavailable (" + st.err + ")"];
    if (r.err) return ["iDRAC could not be reached (" + r.err + "). Disk health loads after iDRAC answers.", "unavailable"];
    return ["Waiting for the first storage poll from iDRAC…", "waiting for iDRAC"];
  }

  function dhBar(pct, label) {
    var wrap = el("div", "dh-prog");
    var p = Math.max(0, Math.min(100, +pct || 0));
    var bar = el("div", "dh-bar", null, wrap);
    bar.setAttribute("role", "progressbar");
    bar.setAttribute("aria-valuemin", "0");
    bar.setAttribute("aria-valuemax", "100");
    bar.setAttribute("aria-valuenow", String(p));
    bar.setAttribute("aria-label", label || "Rebuild");
    el("div", "dh-fill", null, bar).style.width = p + "%";
    el("span", "dh-pct", p + "%", wrap);
    return wrap;
  }
  function dhStatus(r, withState) {
    var main = r.raid_status || r.state || "—";
    var box = el("div", "dh-cell");
    var cls = dhFailed(r) ? "bad" : (dhWarn(r) || dhRebuilding(r) || low(main) === "foreign") ? "wn" : "";
    el("span", "dh-state " + cls, main, box);
    if (withState && r.state && r.state !== main) el("small", null, r.state, box);
    return box;
  }
  function dhTable(title, heads, rows) {
    el("h4", "dh-h", title + " (" + rows.length + ")", dhBody);
    if (!rows.length) { el("p", "note", "None reported.", dhBody); return; }
    var t = el("table", "dh-table", null, el("div", "dh-scroll", null, dhBody));
    var tr = el("tr", null, null, el("thead", null, null, t));
    heads.forEach(function (h) { el("th", null, h, tr).scope = "col"; });
    var tb = el("tbody", null, null, t);
    rows.forEach(function (row) {
      var line = el("tr", row.cls, null, tb);
      row.cells.forEach(function (c) {
        var td = el("td", null, null, line);
        if (c && c.nodeType) td.appendChild(c);
        else td.textContent = has(c) ? String(c) : "—";
      });
    });
  }
  function dhNamed(main, sub, tip) {
    var box = el("div", "dh-cell");
    el("span", "dh-name", main, box);
    if (sub) el("small", null, sub, box);
    if (tip) box.title = tip;
    return box;
  }

  // iDRAC lists drives in no fixed order. Keep controller order, sort by slot.
  function dhSorted(drs) {
    var order = [];
    drs.forEach(function (d) { if (order.indexOf(d.controller_id) < 0) order.push(d.controller_id); });
    function slot(d) { return has(d.slot) ? d.slot : 1e9; }
    return drs.slice().sort(function (a, b) {
      return (order.indexOf(a.controller_id) - order.indexOf(b.controller_id)) || (slot(a) - slot(b));
    });
  }

  function dhPaint(h) {
    var r = (h && h.redfish) || {};
    var st = r.storage || {};
    var fb = dhFallback(r);
    var sum = fb ? null : dhRollup(st);
    if (dhBadge) {
      dhBadge.textContent = "";
      el("span", "dh-lbl", "Storage", dhBadge);
      if (sum) el("span", "dh-pill " + sum.cls, sum.word, dhBadge);
      el("span", null, sum ? sum.text : fb[1], dhBadge);
    }
    if (!dhBody) return;
    dhBody.textContent = "";
    dhSetup.hidden = r.configured !== false;
    dhPoll.disabled = r.configured === false;
    dhNote.className = "dh-note" + (fb && (st.err || r.err) && r.configured !== false ? " err" : "");
    dhNote.textContent = "";
    if (fb) { dhNote.textContent = fb[0]; return; }
    el("span", "dh-pill " + sum.cls, sum.word, dhNote);
    el("span", null, sum.text, dhNote);

    var ctrls = st.controllers || [];
    var many = ctrls.length > 1;
    if (!ctrls.length) el("p", "note", "iDRAC reports no storage controllers with disks.", dhBody);
    var cards = el("div", "dh-ctrls", null, dhBody);
    ctrls.forEach(function (c) {
      var card = el("div", "dh-ctrl", null, cards);
      card.title = c.id || "";
      card.appendChild(dhNamed(c.model || c.name || c.id, (c.firmware ? "Firmware " + c.firmware : "Firmware unknown") + (c.state ? " · " + c.state : "")));
      card.appendChild(dhPill(c.health));
    });

    dhTable("Virtual Disks", ["Name", "RAID", "Capacity", "State", "Rebuild", "Health"], (st.volumes || []).map(function (v) {
      var prog = "—";
      if (has(v.rebuild_pct)) {
        prog = el("div", "dh-cell");
        prog.appendChild(dhBar(v.rebuild_pct, v.op_name));
        if (v.op_name && !dhRebuilding(v)) el("small", null, v.op_name, prog);
      } else if (v.op_name || dhRebuilding(v)) prog = (v.op_name || "Rebuild") + " in progress";
      var sub = [];
      if (many && v.controller_id) sub.push(v.controller_id);
      if (has(v.remaining_redundancy)) sub.push("Redundancy left: " + v.remaining_redundancy);
      return {
        cls: dhFailed(v) ? "bad" : "",
        cells: [dhNamed(v.name || v.id, sub.join(" · "), v.id), v.raid_type, dhBytes(v.capacity_bytes), dhStatus(v, true), prog, dhPill(v.health)]
      };
    }));

    dhTable("Physical Drives", ["Drive / Slot", "Model", "Media", "Capacity", "Status", "Predictive Failure", "SSD Life", "Rebuild", "Health"], dhSorted(st.drives || []).map(function (d) {
      var sub = [];
      if (has(d.slot)) sub.push("Slot " + d.slot);
      if (many && d.controller_id) sub.push(d.controller_id);
      var status = dhStatus(d, false);
      if (d.hotspare) el("small", null, d.hotspare + " spare", status);
      var pred = d.failure_predicted ? el("span", "dh-pred", "PREDICTED FAIL") : dhFailed(d) ? "—" : el("span", "dh-fine", "OK");
      var life = has(d.life_left_pct) ? el("span", dhLowLife(d) ? "dh-state bad" : "", d.life_left_pct + "%") : "—";
      var prog = has(d.rebuild_pct) ? dhBar(d.rebuild_pct, "Rebuild") : dhRebuilding(d) ? "In progress" : "—";
      return {
        cls: (d.failure_predicted || dhFailed(d)) ? "bad" : "",
        cells: [dhNamed(d.name || d.id, sub.join(" · "), d.id), d.model,
          [d.media_type, d.protocol].filter(Boolean).join(" · "), dhBytes(d.capacity_bytes),
          status, pred, life, prog, dhPill(d.health)]
      };
    }));

    var evs = ((h && h.events) || []).filter(function (e) { return e.k === "vd" || e.k === "drive"; });
    if (evs.length) {
      el("h4", "dh-h", "Recent storage events", dhBody);
      var ul = el("ul", "dh-ev", null, dhBody);
      evs.slice().reverse().forEach(function (e) {
        el("li", null, (e.k === "vd" ? "VD · " : "Drive · ") + (e.id || e.a) + ": " + (e.why || "changed"), ul);
      });
    }
  }

  function dhAllowed() {
    // R.isUp() is true while an ISO or firmware upload owns the link.
    return !R.isUp() && R.getAuth() !== false;
  }
  // force skips the interval gate on explicit navigation.
  function dhLoad(force) {
    if (dhBusy || !dhAllowed()) return;
    if (!document.querySelector('.pg.on[data-pg="storage"],.pg.on[data-pg="overview"]')) return;
    var now = Date.now();
    if (!force && dhLast && now - dhLast < (now < dhFastUntil ? 5000 : 10000)) return;
    dhLast = now;
    dhBusy = true;
    R.api("GET", "/host/hardware").then(function (res) {
      if (!res.ok) throw new Error(String(res.status));
      return res.json();
    }).then(function (h) {
      var r = (h && h.redfish) || {};
      var evs = ((h && h.events) || []).filter(function (e) { return e.k === "vd" || e.k === "drive"; });
      var key = JSON.stringify([r.configured, r.err, r.storage, evs]);
      if (key === dhSeen) return;
      if (dhSeen && dhMsg && dhMsg.getAttribute("data-wait")) { dhMsg.textContent = ""; dhMsg.removeAttribute("data-wait"); }
      dhSeen = key;
      dhPaint(h);
    }).catch(function () {
      if (!dhSeen && dhNote) dhNote.textContent = "Could not load disk health from the hypervisor.";
    }).then(function () { dhBusy = false; });
  }
  function dhSay(text, wait) {
    dhMsg.textContent = text;
    if (wait) dhMsg.setAttribute("data-wait", "1");
    else dhMsg.removeAttribute("data-wait");
  }
  function dhPollNow() {
    if (!dhAllowed()) { dhSay("Polling is paused while an upload runs or you are signed out."); return; }
    dhPoll.disabled = true;
    dhSay("Requesting poll…");
    R.api("POST", "/host/hardware/poll").then(function (res) {
      dhPoll.disabled = res.status === 409;
      if (res.ok) {
        dhFastUntil = Date.now() + 90000;
        dhSay("Poll requested. iDRAC can take up to a minute to answer.", true);
        setTimeout(function () { if (dhMsg.getAttribute("data-wait") && Date.now() >= dhFastUntil) dhSay(""); }, 90500);
      } else dhSay(res.status === 409 ? "iDRAC is not configured." : "Poll refused (" + res.status + ").");
    }).catch(function () {
      dhPoll.disabled = false;
      dhSay("Poll request did not reach the hypervisor.");
    });
  }

  if (dhSum && dhSum.parentNode) {
    dhBadge = el("button", "dh-badge");
    dhBadge.type = "button";
    dhBadge.id = "dh-badge";
    dhBadge.title = "Open disk health";
    el("span", "dh-lbl", "Storage", dhBadge);
    el("span", null, "not loaded", dhBadge);
    dhBadge.addEventListener("click", function () { go("storage"); dhLoad(true); });
    dhSum.parentNode.insertBefore(dhBadge, dhSum.nextSibling);
  }
  if (dhPage) {
    var dhPanel = el("div", "panel", null, dhPage);
    dhPanel.id = "dh-panel";
    var dhHead = el("div", "dh-head", null, dhPanel);
    el("h3", null, "Disk & Controller Health (iDRAC Redfish)", dhHead);
    var dhActs = el("div", "acts", null, dhHead);
    dhSetup = el("button", "ghost", "Configure iDRAC", dhActs);
    dhSetup.type = "button";
    dhSetup.hidden = true;
    dhSetup.addEventListener("click", function () {
      go("config");
      var tab = document.querySelector('[data-sub="idrac"]');
      if (tab) tab.click();
    });
    dhPoll = el("button", "ghost", "Poll iDRAC now", dhActs);
    dhPoll.type = "button";
    dhPoll.id = "dh-poll";
    dhPoll.addEventListener("click", dhPollNow);
    dhMsg = el("p", "note dh-msg", "", dhPanel);
    dhMsg.setAttribute("role", "status");
    dhNote = el("p", "dh-note", "Loading disk health…", dhPanel);
    dhBody = el("div", null, null, dhPanel);
  }
  if (dhPage || dhBadge) {
    document.querySelectorAll('[data-go="storage"],[data-go="overview"],[data-jump]').forEach(function (b) {
      b.addEventListener("click", function () { setTimeout(function () { dhLoad(true); }, 0); });
    });
    setInterval(function () { dhLoad(false); }, 1000);
    setTimeout(function () { dhLoad(false); }, 300);
  }

  var lastAuth = R.getAuth ? R.getAuth() : null;
  var prevAuth = R.onAuth;
  R.onAuth = function (ok) {
    if (prevAuth) prevAuth(ok);
    var became = ok === true && lastAuth !== true;
    lastAuth = ok;
    if (became) dhLoad(true);
    else if (ok !== false) dhLoad(false);
  };
  var prevSpare = R.onSpare;
  R.onSpare = function (b) {
    if (prevSpare) prevSpare(b);
    dhLoad(false);
  };
  var prevSync = R.syncOverview;
  R.syncOverview = function () {
    if (prevSync) prevSync();
    dhLoad(false);
  };

  // app2.js loads after app.js, so auth and overview may already be live.
  if (!R.getAuth || R.getAuth() !== false) dhLoad(true);
})();

// ADR-029 §2 console polish and §3.1 Mount Tools.
(function () {
  var R = window.__raynu;
  if (!R || !R.api) return;

  function $(id) { return document.getElementById(id); }
  function el(tag, cls, text, parent) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text) n.textContent = text;
    if (parent) parent.appendChild(n);
    return n;
  }
  function btn(text, fn, parent, cls) {
    var b = el("button", cls || "ghost", text, parent);
    b.type = "button";
    b.addEventListener("click", fn);
    return b;
  }
  function post(path, body) {
    return fetch(path, { method: "POST", headers: { Authorization: R.auth(), "Content-Type": "text/plain" }, body: body });
  }
  function wait(ms) { return new Promise(function (r) { setTimeout(r, ms); }); }
  function watch(node, fn, opts) {
    if (node) new MutationObserver(fn).observe(node, opts || { childList: true });
  }
  function guests() { var b = R.getSpare && R.getSpare(); return (b && b.guests) || []; }
  function vmName(vm) { return vm.display_name || (vm.agent && vm.agent.hostname) || (vm.seed && vm.seed.hostname) || vm.name || "guest"; }
  function isWin(vm) { return vm.image_type === "windows_iso"; }
  function vmOff(vm) {
    var m = /\/disk\/(\d+)\//.exec(vm.boot || "");
    return m ? m[1] : (vm.id === 1 ? "0" : "");
  }
  function releaseCapture() {
    try { if (document.exitPointerLock) document.exitPointerLock(); } catch (e) {}
  }
  function go(page) { if (R.show) R.show(page); }

  var cv = $("fb-cv");
  var sel = $("g-slot"), fbBtn = $("btn-fb"), bezel = cv && cv.parentNode;
  var kq = Promise.resolve();
  var paintWho = null;
  function fbOn() { return fbBtn && fbBtn.textContent.indexOf("Pause") === 0; }
  function focusCv() { if (cv && cv.focus) cv.focus({ preventScroll: true }); }
  function kbd(codes) {
    var path = "/console/kbd" + (!sel || sel.value === "" ? "" : "/" + sel.value);
    kq = kq.then(function () { return post(path, codes); }).catch(function () {});
  }
  function fsEl() { return document.fullscreenElement || document.webkitFullscreenElement; }

  if (cv && sel && fbBtn && !$("btn-fs")) {
    var bar = el("div", "fs-bar", "", bezel);
    var who = el("span", "fs-who", "", bar);
    paintWho = function () {
      var on = guests().filter(function (vm) { return vm.stop && vm.act !== "ISO"; });
      var vm = sel.value === "" ? (on.length === 1 ? on[0] : null) : on.filter(function (g) { return String(g.slot) === sel.value; })[0];
      who.textContent = (sel.value === "" ? "Console owner" : "Slot " + sel.value) + (vm ? " · #" + vm.id + " " + vmName(vm) : "");
    };
    [["Ctrl+Alt+Del", "1d 38 e0 53 e0 d3 b8 9d"], ["Esc", "01 81"], ["Tab", "0f 8f"], ["Enter", "1c 9c"]].forEach(function (k) {
      btn(k[0], function () { kbd(k[1]); }, bar);
    });
    btn("Exit", function () { (document.exitFullscreen || document.webkitExitFullscreen).call(document); }, bar, "pri");
    var fsBtn = btn("Fullscreen", function () {
      var req = bezel.requestFullscreen || bezel.webkitRequestFullscreen;
      Promise.resolve(req ? req.call(bezel) : Promise.reject()).catch(function () { R.setS("Fullscreen unavailable"); });
    }, fbBtn.parentNode);
    fsBtn.id = "btn-fs";
    fbBtn.parentNode.insertBefore(fsBtn, $("fb-st"));
    [fbBtn.parentNode, bar].forEach(function (row) {
      row.addEventListener("click", function (e) {
        if (e.target.tagName !== "BUTTON") return;
        if (fbOn() || row === bar) { e.target.blur(); focusCv(); }
      });
    });
    ["fullscreenchange", "webkitfullscreenchange"].forEach(function (ev) {
      document.addEventListener(ev, function () {
        var on = fsEl() === bezel;
        bezel.classList.toggle("fs", on);
        if (on) { paintWho(); focusCv(); } else releaseCapture();
      });
    });
    ["keydown", "keyup"].forEach(function (ev) {
      cv.addEventListener(ev, function (e) {
        if (e.code !== "NumpadEnter") return;
        e.preventDefault();
        if (!e.repeat) kbd(ev === "keydown" ? "e0 1c" : "e0 9c");
      });
    });
  }

  var keys = $("g-keys"), keysBtn = $("btn-keys"), sending = false;
  function sendChunk(chunk, tries) {
    return post("/console/keys", chunk).then(function (res) {
      if (res.status === 503 && tries < 5) return wait(100).then(function () { return sendChunk(chunk, tries + 1); });
      if (!res.ok) throw res.status;
    });
  }
  function sendPaced(e) {
    if (e.type === "keydown" && e.key !== "Enter") return;
    e.preventDefault();
    e.stopImmediatePropagation();
    var text = keys.value;
    if (!text || sending) return;
    sending = true;
    var enc = new TextEncoder(), parts = [], cur = "", n = 0;
    Array.from(text.charCodeAt(text.length - 1) === 13 ? text : text + "\r").forEach(function (ch) {
      var len = enc.encode(ch).length;
      if (n + len > 12) { parts.push(cur); cur = ""; n = 0; }
      cur += ch;
      n += len;
    });
    parts.push(cur);
    parts.reduce(function (p, part, i) {
      return p.then(function () { return i ? wait(60) : 0; }).then(function () { return sendChunk(part, 0); });
    }, Promise.resolve()).then(function () {
      if (keys.value === text) keys.value = "";
      R.setS("Sent keys");
    }, function (err) {
      R.setS("Keys failed" + (typeof err === "number" ? " (" + err + ")" : ""));
    }).then(function () { sending = false; });
  }
  if (keys && keysBtn && !keysBtn.getAttribute("data-paced")) {
    keysBtn.setAttribute("data-paced", "1");
    keysBtn.addEventListener("click", sendPaced, true);
    keys.addEventListener("keydown", sendPaced, true);
  }

  function openConsole(vm) {
    if (vm.slot != null && sel && sel.value !== String(vm.slot)) {
      sel.value = String(vm.slot);
      sel.dispatchEvent(new Event("change"));
    }
    go("activity");
    var display = document.querySelector('[data-asub="display"]');
    if (display) display.click();
    if (fbBtn && !fbOn()) fbBtn.click();
    focusCv();
  }

  var list = $("spare-list");
  var note = list && list.parentNode ? list.parentNode.querySelector(".tools-note") : null;
  if (list && !note) {
    note = el("p", "tools-note");
    note.setAttribute("role", "status");
    list.before(note);
  }
  function say(text) { if (note) note.textContent = text; R.setS(text); }
  function toggleTools(vm) {
    if (R.isUp && R.isUp()) return;
    var on = !vm.tools, id = "Guest " + vm.id + ": ";
    R.api("POST", "/perc/guests/disk/" + vmOff(vm) + "/tools/" + (on ? "mount" : "unmount")).then(function (res) {
      return res.json().catch(function () { return {}; }).then(function (j) {
        var cmd = isWin(vm) ? "powershell -ExecutionPolicy Bypass -File D:\\install-windows.ps1"
          : "sudo mount -o ro /dev/disk/by-label/RAYNUTOOLS /mnt && sudo bash /mnt/install-linux.sh";
        if (!res.ok) say(id + "Tools refused (" + (j.reason || res.status) + ")");
        else if (!on) say(id + (j.pending_reboot ? "Reboot guest to detach Tools ISO" : "Tools ISO ejected"));
        else if (j.pending_reboot) say(id + "Reboot guest to attach Tools ISO, then run: " + cmd);
        else say(id + (j.live || vm.stop ? "Tools ISO mounted. Run: " : "Tools ISO attaches on Start. Then run: ") + cmd);
        return R.loadSpare();
      });
    }).catch(function () { say(id + "Tools request dropped"); });
  }
  function placeAfterStop(acts, node) {
    var stop = null;
    Array.prototype.forEach.call(acts.children, function (child) {
      if (!stop && child.tagName === "BUTTON" && child.textContent === "Stop") stop = child;
    });
    var anchor = stop ? stop.nextSibling : null;
    while (anchor && anchor.classList && (anchor.classList.contains("console-btn") || anchor.classList.contains("tools-btn"))) {
      anchor = anchor.nextSibling;
    }
    acts.insertBefore(node, anchor);
  }
  function decorateGuests() {
    if (!list) return;
    var all = guests();
    list.querySelectorAll(":scope > .row").forEach(function (row) {
      var acts = row.querySelector(".acts");
      var idEl = row.querySelector(".id");
      if (!acts || !idEl || row.getAttribute("data-rx")) return;
      var id = idEl.textContent;
      var vm = all.filter(function (g) { return String(g.id) === id; })[0];
      if (!vm) return;
      row.setAttribute("data-rx", "1");
      if (vm.stop && cv && !acts.querySelector(".console-btn")) {
        placeAfterStop(acts, btn("Console", function () { openConsole(vm); }, null, "ghost console-btn"));
      }
      if (vm.act !== "ISO" && vmOff(vm) && !vm.template && !vm.cloning && !acts.querySelector(".tools-btn")) {
        placeAfterStop(acts, btn(vm.tools ? "Eject Tools" : "Mount Tools", function () { toggleTools(vm); }, null, vm.tools ? "ghost tools-btn tools-on" : "ghost tools-btn"));
      }
    });
  }

  var disks = $("ds-disks");
  function labelDisks() {
    if (!disks) return;
    var all = guests();
    disks.querySelectorAll(".row").forEach(function (row) {
      var cell = row.children[1];
      var m = cell && /@(\d+) MiB/.exec(cell.firstChild ? cell.firstChild.textContent : "");
      if (!m) return;
      var vm = all.filter(function (g) { return g.act !== "ISO" && String(g.off_mib) === m[1]; })[0];
      var text = vm ? "#" + vm.id + " · " + vmName(vm) + (isWin(vm) ? " (Windows)" : "") + (vm.template ? " (Template)" : "") : "";
      if (row.getAttribute("data-label") === text) return;
      row.setAttribute("data-label", text);
      var badge = cell.querySelector(".ds-label");
      if (!text) { if (badge) badge.remove(); return; }
      (badge || el("span", "ds-label", "", cell)).textContent = text;
    });
  }
  watch(disks, labelDisks);
  if (disks && !$("ds-xfer")) {
    var note = el("p", "note ds-xfer", "Export or import a stopped disk with the CLI: raynu disk export <off> --out disk.qcow2 --format qcow2 · raynu disk import disk.vmdk", disks.parentNode);
    note.id = "ds-xfer";
    disks.parentNode.insertBefore(note, disks);
  }

  var fill = $("iso-fill"), tile = $("t-iso"), isoDot = $("d-iso"), status = $("status");
  var file = $("f-file");
  var upName = "", saved = null;
  function syncUpload() {
    if (!tile || !fill || !isoDot || !status) return;
    var mine = tile.textContent.indexOf("Uploading ") === 0;
    // R.isUp() also covers firmware staging.
    if (R.isUp && R.isUp() && !upName && /^ISO \d+%/.test(status.textContent)) upName = (file && file.files[0] || {}).name || "ISO";
    if (R.isUp && R.isUp() && upName) {
      if (!mine) saved = [tile.textContent, isoDot.className];
      var want = "Uploading " + (parseInt(fill.style.width, 10) || 0) + "%";
      if (!mine || !tile.firstChild || tile.firstChild.textContent !== want) {
        tile.replaceChildren(want, el("small", "kpi-sub", upName));
        isoDot.className = "dot wn";
      }
      return;
    }
    if (saved) {
      if (mine) { tile.textContent = saved[0]; isoDot.className = saved[1]; }
      saved = null;
      upName = "";
    }
  }
  watch(fill, syncUpload, { attributes: true });
  watch(status, syncUpload);
  watch(tile, syncUpload);

  var vnic = $("vnic");
  if (vnic && !$("vnic-note")) {
    el("p", "vnic-note", "A saved Manual or DHCP-pinned IP is delivered as an SMBIOS Type 11 credential and auto-configures systemd-networkd guests (Ubuntu) on boot. Windows, Debian, openSUSE, and Rocky guests ignore it and use LAN DHCP or a static IP set inside the guest OS. Saving a vNIC still assigns its deterministic MAC address.", vnic).id = "vnic-note";
  }

  var prevSpare = R.onSpare, prevSync = R.syncOverview;
  function refresh() { decorateGuests(); labelDisks(); if (paintWho) paintWho(); }
  R.onSpare = function (b) { if (prevSpare) prevSpare(b); refresh(); };
  R.syncOverview = function () { if (prevSync) prevSync(); syncUpload(); };
  refresh();
  syncUpload();
})();

// C12 thin provisioning.
(function () {
  var R = window.__raynu; if (!R || !R.api) return;
  var lastAuth = R.getAuth ? R.getAuth() : null, lastAt = 0, busy = false;
  function $(id) { return document.getElementById(id); }
  function mib(n) { return Math.round((n || 0) / 1048576); }
  function card() {
    var ds = $("ds"); if (!ds || $("thin-card")) return;
    var box = document.createElement("div");
    box.id = "thin-card"; box.className = "thin-card";
    box.innerHTML = "<h3>Thin Provisioning</h3><p id=\"thin-line\" class=\"empty\">No thin pool</p>"
      + "<div class=\"toolbar\"><label>Pool MiB <input id=\"thin-pool-mib\" type=\"number\" min=\"64\" value=\"1024\"/></label>"
      + "<button class=\"pri\" id=\"thin-pool-new\" type=\"button\">Create thin pool</button>"
      + "<button class=\"ghost\" id=\"thin-pool-del\" type=\"button\">Delete thin pool</button></div>"
      + "<div class=\"toolbar\"><label>Virtual MiB <input id=\"thin-virt-mib\" type=\"number\" min=\"64\" value=\"10240\"/></label>"
      + "<button class=\"pri\" id=\"thin-disk-new\" type=\"button\">Carve thin disk</button></div>"
      + "<div id=\"thin-disks\"></div>";
    ds.appendChild(box);
    $("thin-pool-new").onclick = function () { post("/perc/thin/pool", { pool_mib: Number($("thin-pool-mib").value) }); };
    $("thin-pool-del").onclick = function () { if (!confirm("Delete thin pool?")) return; post("/perc/thin/pool/delete"); };
    $("thin-disk-new").onclick = function () { post("/perc/thin/disks", { virtual_mib: Number($("thin-virt-mib").value) }); };
  }
  function post(path, body) {
    R.api("POST", path, body ? JSON.stringify(body) : undefined).then(function (res) {
      if (R.setS) R.setS(res.ok ? "Thin store updated" : ("Thin refused (" + res.status + ")"));
      load(true); if (R.loadSpare) R.loadSpare();
      var rf = $("btn-refresh"); if (rf) rf.click();
    }).catch(function () { if (R.setS) R.setS("Thin request dropped"); });
  }
  var lastThin = null;
  function tagRows(j) {
    document.querySelectorAll("#ds-disks .row").forEach(function (row) {
      var cell = row.children[1];
      var m = cell && /@(\d+) MiB/.exec(cell.textContent || "");
      if (!m) return;
      var hit = ((j && j.disks) || []).some(function (d) { return String(Math.round(d.off / 1048576)) === m[1]; });
      var tag = cell.querySelector(".thin-tag");
      if (hit && !tag) {
        tag = document.createElement("span"); tag.className = "thin-tag"; tag.textContent = "THIN";
        cell.appendChild(tag);
      } else if (!hit && tag) tag.remove();
      var acts = row.children[2];
      if (acts) {
        var grow = acts.querySelector("button");
        if (grow && grow.textContent === "Grow") grow.disabled = !!hit || grow.disabled;
      }
    });
  }
  function paint(j) {
    lastThin = j;
    card();
    var line = $("thin-line"), list = $("thin-disks"); if (!line) return;
    if (!j || !j.exists) { line.textContent = "No thin pool"; if (list) list.innerHTML = ""; tagRows(j); return; }
    var warn = j.warn_95 ? " · 95% FULL" : (j.warn_80 ? " · 80% WARN" : "");
    line.className = j.warn_95 ? "thin-warn95" : (j.warn_80 ? "thin-warn80" : "");
    line.textContent = "Pool " + mib(j.pool_bytes) + " MiB · allocated " + mib(j.allocated_bytes)
      + " / virtual " + mib(j.virtual_total_bytes) + " MiB · overcommit " + (j.overcommit_pct || 0) + "%" + warn;
    if (!list) return;
    list.innerHTML = "";
    (j.disks || []).forEach(function (d) {
      var row = document.createElement("div");
      row.className = "thin-disk";
      row.textContent = "THIN @" + mib(d.off) + " MiB · " + mib(d.allocated_bytes) + " / " + mib(d.virtual_bytes) + " MiB";
      list.appendChild(row);
    });
    tagRows(j);
  }
  function load(force) {
    card();
    if (busy) return;
    var now = Date.now();
    if (!force && now - lastAt < 10000) return;
    lastAt = now; busy = true;
    R.api("GET", "/perc/thin").then(function (res) {
      busy = false;
      if (res.ok) res.json().then(paint).catch(function () {});
    }).catch(function () { busy = false; });
  }
  var prevAuth = R.onAuth;
  R.onAuth = function (ok) {
    if (prevAuth) prevAuth(ok);
    var became = ok === true && lastAuth !== true;
    lastAuth = ok;
    if (became) load(true); else if (ok !== false) load(false);
  };
  var prevSpare = R.onSpare;
  R.onSpare = function (b) { if (prevSpare) prevSpare(b); load(false); };
  var dsDisks = $("ds-disks");
  if (dsDisks && window.MutationObserver) {
    new MutationObserver(function () { if (lastThin) tagRows(lastThin); }).observe(dsDisks, { childList: true, subtree: true });
  }
  if (!R.getAuth || R.getAuth() !== false) load(true);
})();
// C15 backup
(function(){var R=window.__raynu;if(!R||!R.api)return;var ds=document.getElementById("ds");if(!ds)return;var c=document.createElement("div");c.className="panel bk-card";
c.innerHTML="<h3>Scheduled Backup</h3><div class=fgrid><label>Target IP<input id=bk-host></label><label>Port<input id=bk-port type=number value=9000></label><label>Path<input id=bk-path value=/backup/disk.raw></label><label>Token<input id=bk-tok type=password></label><label>Disk<select id=bk-disk></select></label><label>Interval<input id=bk-int type=number value=60></label><label>Enabled<input id=bk-on type=checkbox></label></div><div class=toolbar><button class=pri id=bk-save type=button>Save backup</button><button class=ghost id=bk-run type=button>Run backup now</button><button class=ghost id=bk-can type=button>Cancel backup</button></div><p class=note id=bk-prog></p><p class=bk-badge id=bk-last></p>";
ds.after(c);
var $=function(id){return document.getElementById(id)},A=R.getAuth?R.getAuth():null,t0=0,run=0,filled=0,sig="",gSig="",wantOff="";
function signed(){return !R.getAuth||R.getAuth()!==false}
function vis(){return ds.offsetParent!==null}
function gsig(b){var g=((b||(R.getSpare&&R.getSpare())||{}).guests)||[],s="";g.forEach(function(vm){var m=String(vm.boot||"").match(/\/disk\/(\d+)\//);if(m)s+=m[1]+"="+(vm.display_name||vm.name||m[1])+";"});return s}
function disks(keep){if(keep)wantOff=String(keep);if(!vis()||!signed())return;var map={},g=((R.getSpare&&R.getSpare())||{}).guests||[];g.forEach(function(vm){var m=String(vm.boot||"").match(/\/disk\/(\d+)\//);if(m)map[m[1]]=vm.display_name||vm.name||m[1]});
R.api("GET","/perc/disks").then(function(r){return r.json()}).then(function(j){var sel=$("bk-disk");if(!sel)return;var rows=[],next="";(j.disks||[]).forEach(function(d){var lab=(map[d.off]||d.off)+" "+d.mib+"M";rows.push([d.off,lab]);next+=d.off+":"+lab+"|"});if(next!==sig&&document.activeElement!==sel){var cur=wantOff||sel.value;sig=next;sel.innerHTML="";rows.forEach(function(p){var o=document.createElement("option");o.value=p[0];o.textContent=p[1];sel.appendChild(o)});if(cur)sel.value=cur}if(wantOff&&document.activeElement!==sel){var hit=0;for(var i=0;i<sel.options.length;i++)if(String(sel.options[i].value)===wantOff)hit=1;if(hit){sel.value=wantOff;wantOff=""}}}).catch(function(){})}
function paint(j){run=!!j.running;$("bk-prog").textContent=run?("Sending "+(j.bytes_sent/1048576).toFixed(1)+" / "+(j.bytes_total/1048576).toFixed(1)+" MiB ("+j.pct+"%)"):""
var sha=String(j.last_sha256||"").slice(0,16),seen=!!(j.last_ok||j.last_err);$("bk-last").textContent=seen?((j.last_ok?"OK":"Error "+(j.last_err||""))+(j.last_unix?" "+j.last_unix:"")+(sha?" "+sha:"")):"none";
$("bk-last").className="bk-badge"+(seen?(j.last_ok?" ok":" bad"):"");
if(!filled){$("bk-host").value=j.host!=="0.0.0.0"?j.host:"";$("bk-port").value=j.port||9000;$("bk-path").value=j.path||"/backup/disk.raw";$("bk-int").value=j.interval_mins;$("bk-on").checked=!!j.enabled;$("bk-tok").placeholder=j.has_token?"saved":"";disks(String(j.disk_off||""));filled=1}}
function load(f){if(R.getAuth&&R.getAuth()===false)return;if(!f&&!run&&ds.offsetParent===null)return;var n=Date.now();if(!f&&n-t0<(run?2000:7000))return;t0=n;R.api("GET","/perc/backup").then(function(r){return r.ok?r.json():0}).then(function(j){if(j)paint(j)}).catch(function(){})}
function post(p,b,ok){R.api("POST",p,b).then(function(r){return r.json().catch(function(){return {}}).then(function(j){if(R.setS)R.setS(r.ok?ok:"Refused ("+(j.reason||r.status)+")")})}).then(function(){if(p.indexOf("config")>=0)filled=0;load(1)}).catch(function(){if(R.setS)R.setS("Dropped")})}
$("bk-save").onclick=function(){var b={enabled:$("bk-on").checked,disk_off:+$("bk-disk").value||0,interval_mins:+$("bk-int").value||0,host:$("bk-host").value.trim(),port:+$("bk-port").value||0,path:$("bk-path").value.trim()};if($("bk-tok").value)b.token=$("bk-tok").value;post("/perc/backup/config",JSON.stringify(b),"Backup saved");$("bk-tok").value=""};
$("bk-run").onclick=function(){post("/perc/backup/run","{}","Backup started")};
$("bk-can").onclick=function(){post("/perc/backup/cancel","{}","Backup canceled")};
var prev=R.onAuth;R.onAuth=function(ok){if(prev)prev(ok);var became=ok===true&&A!==true;A=ok;if(became){filled=0;load(1);disks()}};
var prevSpare=R.onSpare;R.onSpare=function(b){if(prevSpare)prevSpare(b);var s=gsig(b);if(s!==gSig){gSig=s;disks()}};
var box=$("ds-disks");if(box&&window.MutationObserver)new MutationObserver(function(){disks()}).observe(box,{childList:true});
setInterval(function(){load(0)},2000);if(!R.getAuth||R.getAuth()!==false)load(1)
})();
// C19 NFS
(function(){var R=window.__raynu;if(!R||!R.api)return;var ds=document.getElementById("ds");if(!ds)return;var c=document.createElement("div");c.className="panel nfs-card";
c.innerHTML="<h3>NFSv3 Datastore</h3><div class=fgrid><label>Host IP<input id=nfs-host></label><label>Export path<input id=nfs-exp value=/export></label><label>NFS Port<input id=nfs-np type=number value=0></label><label>Mount Port<input id=nfs-mp type=number value=0></label></div><div class=toolbar><button class=pri id=nfs-save type=button>Save NFS</button><button class=ghost id=nfs-mnt type=button>Mount</button><button class=ghost id=nfs-ref type=button>Refresh</button><button class=ghost id=nfs-um type=button>Unmount</button></div><p class=note id=nfs-st></p><div class=nfs-files id=nfs-files></div><div class=toolbar><input id=nfs-new placeholder=filename><button class=ghost id=nfs-cr type=button>Create file</button></div>";
var bk=document.querySelector(".bk-card");if(bk)bk.after(c);else ds.after(c);
var $=function(id){return document.getElementById(id)},A=R.getAuth?R.getAuth():null,t0=0,busy=0,filled=0;
function vis(){return ds.offsetParent!==null}
function paint(j){busy=!!j.busy;var free=((j.abytes||0)/1048576).toFixed(0),tot=((j.tbytes||0)/1048576).toFixed(0);var sha=String(j.last_sha256||"").slice(0,16);
$("nfs-st").textContent=(j.mounted?"mounted":"unmounted")+" · "+free+" / "+tot+" MiB"+(j.busy?" · "+(j.op||"op")+" "+(j.bytes_done||0)+"/"+(j.bytes_total||0):"")+(j.last_err?" · "+j.last_err:"")+(sha&&j.last_ok?" · "+sha:"");
if(!filled){$("nfs-host").value=j.host!=="0.0.0.0"?j.host:"";$("nfs-exp").value=j.export||"/export";$("nfs-np").value=j.nfs_port||0;$("nfs-mp").value=j.mount_port||0;filled=1}
var box=$("nfs-files");if(document.activeElement&&box.contains(document.activeElement))return;box.innerHTML="";(j.files||[]).forEach(function(f){var row=document.createElement("div");row.textContent=f.name+" "+f.size+" ";var b=document.createElement("button");b.type="button";b.className="ghost";b.textContent="Delete";b.onclick=function(){post("/perc/nfs/files/delete",JSON.stringify({name:f.name}),"Deleted")};row.appendChild(b);box.appendChild(row)})}
function load(f){if(R.getAuth&&R.getAuth()===false)return;if(!f&&!busy&&!vis())return;var n=Date.now();if(!f&&n-t0<(busy?2000:7000))return;t0=n;R.api("GET","/perc/nfs").then(function(r){return r.ok?r.json():0}).then(function(j){if(j)paint(j)}).catch(function(){})}
function post(p,b,ok){R.api("POST",p,b).then(function(r){return r.json().catch(function(){return {}}).then(function(j){if(R.setS)R.setS(r.ok?ok:"Refused ("+(j.reason||r.status)+")")})}).then(function(){if(p.indexOf("config")>=0)filled=0;load(1)}).catch(function(){if(R.setS)R.setS("Dropped")})}
$("nfs-save").onclick=function(){post("/perc/nfs/config",JSON.stringify({enabled:true,host:$("nfs-host").value.trim(),export:$("nfs-exp").value.trim(),nfs_port:+$("nfs-np").value||0,mount_port:+$("nfs-mp").value||0}),"NFS saved")};
$("nfs-mnt").onclick=function(){post("/perc/nfs/mount","{}","Mount started")};
$("nfs-ref").onclick=function(){post("/perc/nfs/refresh","{}","Refresh started")};
$("nfs-um").onclick=function(){post("/perc/nfs/unmount","{}","Unmount started")};
$("nfs-cr").onclick=function(){post("/perc/nfs/files/create",JSON.stringify({name:$("nfs-new").value.trim()}),"Create started")};
var prev=R.onAuth;R.onAuth=function(ok){if(prev)prev(ok);var became=ok===true&&A!==true;A=ok;if(became){filled=0;load(1)}};
setInterval(function(){load(0)},2000);if(!R.getAuth||R.getAuth()!==false)load(1)
})();
// C18 iSCSI
(function(){var R=window.__raynu;if(!R||!R.api)return;var ds=document.getElementById("ds");if(!ds)return;var c=document.createElement("div");c.className="panel is-card";
c.innerHTML="<h3>iSCSI SAN (MPIO)</h3><div class=fgrid><label>Target IQN<input id=is-iqn></label><label>Path 0 IP<input id=is-p0></label><label>Path 0 Port<input id=is-p0p type=number value=3260></label><label>Path 1 IP<input id=is-p1></label><label>Path 1 Port<input id=is-p1p type=number value=3260></label><label>LUN<input id=is-lun type=number value=0></label><label>Policy<select id=is-pol><option>failover</option><option>round_robin</option></select></label><label>CHAP User<input id=is-user></label><label>CHAP Secret<input id=is-sec type=password></label></div><div class=toolbar><button class=pri id=is-save type=button>Save iSCSI</button><button class=ghost id=is-disc type=button>Discover</button><button class=ghost id=is-login type=button>Login</button><button class=ghost id=is-probe type=button>Probe</button><button class=ghost id=is-out type=button>Logout</button></div><p class=is-badge id=is-st></p>";
var nfs=document.querySelector(".nfs-card");if(nfs)nfs.after(c);else{var bk=document.querySelector(".bk-card");if(bk)bk.after(c);else ds.after(c);}
var $=function(id){return document.getElementById(id)},A=R.getAuth?R.getAuth():null,t0=0,filled=0,busy=0;
function vis(){return ds.offsetParent!==null}
function paint(j){busy=!!j.busy;var p0=j.path0||{},p1=j.path1||{};
$("is-st").textContent=(j.logged_in?(j.vendor||"")+" "+(j.product||"")+" "+Math.round((j.capacity||0)/1048576)+" MiB":"idle")+" · P0 "+(p0.state||"")+" "+(p0.cmds_ok||0)+"/"+(p0.cmds_err||0)+" · P1 "+(p1.state||"")+" "+(p1.cmds_ok||0)+"/"+(p1.cmds_err||0)+" · active "+(j.active_path||0)+" · fo "+(j.failover_count||0)+(j.last_sha256?" · "+String(j.last_sha256).slice(0,16):"")+(j.last_err?" · "+j.last_err:"")+(j.targets&&j.targets.length?" · "+j.targets.map(function(t){return t.name}).join(","):"");
if(!filled){if(document.activeElement!==$("is-iqn"))$("is-iqn").value=j.target_iqn||"";if(document.activeElement!==$("is-p0"))$("is-p0").value=j.path0_ip&&j.path0_ip!=="0.0.0.0"?j.path0_ip:"";if(document.activeElement!==$("is-p0p"))$("is-p0p").value=j.path0_port||3260;if(document.activeElement!==$("is-p1"))$("is-p1").value=j.path1_ip&&j.path1_ip!=="0.0.0.0"?j.path1_ip:"";if(document.activeElement!==$("is-p1p"))$("is-p1p").value=j.path1_port||3260;if(document.activeElement!==$("is-lun"))$("is-lun").value=j.lun||0;if(document.activeElement!==$("is-pol"))$("is-pol").value=j.mpio_policy||"failover";if(document.activeElement!==$("is-user"))$("is-user").value=j.chap_user||"";$("is-sec").placeholder=j.has_chap?"saved":"";filled=1}}
function load(f){if(R.getAuth&&R.getAuth()===false)return;if(!f&&!busy&&!vis())return;var n=Date.now();if(!f&&n-t0<(busy?1500:7000))return;t0=n;R.api("GET","/perc/iscsi").then(function(r){return r.ok?r.json():0}).then(function(j){if(j)paint(j)}).catch(function(){})}
function post(p,b,ok){R.api("POST",p,b).then(function(r){return r.json().catch(function(){return {}}).then(function(j){if(R.setS)R.setS(r.ok?ok:"Refused ("+(j.reason||r.status)+")")})}).then(function(){if(p.indexOf("config")>=0)filled=0;load(1)}).catch(function(){if(R.setS)R.setS("Dropped")})}
$("is-save").onclick=function(){var b={enabled:true,target_iqn:$("is-iqn").value.trim(),path0_ip:$("is-p0").value.trim(),path0_port:+$("is-p0p").value||3260,path1_ip:$("is-p1").value.trim(),path1_port:$("is-p1").value.trim()?+$("is-p1p").value||3260:0,lun:+$("is-lun").value||0,mpio_policy:$("is-pol").value,chap_user:$("is-user").value.trim()};if($("is-sec").value)b.chap_secret=$("is-sec").value;post("/perc/iscsi/config",JSON.stringify(b),"iSCSI saved");$("is-sec").value=""};
$("is-disc").onclick=function(){post("/perc/iscsi/discover","{}","Discover started")};
$("is-login").onclick=function(){post("/perc/iscsi/login","{}","Login started")};
$("is-probe").onclick=function(){post("/perc/iscsi/probe","{}","Probe started")};
$("is-out").onclick=function(){post("/perc/iscsi/logout","{}","Logout started")};
var prev=R.onAuth;R.onAuth=function(ok){if(prev)prev(ok);var became=ok===true&&A!==true;A=ok;if(became){filled=0;load(1)}};
setInterval(function(){load(0)},2000);if(!R.getAuth||R.getAuth()!==false)load(1)
})();

if (!document.querySelector('script[src="/app3.js"]')) {
  var app3 = document.createElement("script");
  app3.src = "/app3.js";
  document.head.appendChild(app3);
}
