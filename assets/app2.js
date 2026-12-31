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
