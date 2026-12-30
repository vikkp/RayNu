(function () {
  var R = window.__raynu;
  if (!R) return;

  var cv = document.getElementById("fb-cv");
  var accX = 0;
  var accY = 0;
  var buttons = 0;
  var lastPost = 0;
  var dragging = false;
  var lastX = 0;
  var lastY = 0;
  var mq = Promise.resolve();

  function slotPath() {
    var sel = document.getElementById("g-slot");
    var v = sel ? sel.value : "";
    return v === "" ? "/console/mouse" : "/console/mouse/" + v;
  }

  function postMouse(dx, dy, btn) {
    var body = String(dx) + " " + String(dy) + " " + String(btn);
    mq = mq.then(function () {
      return fetch(slotPath(), {
        method: "POST",
        headers: { Authorization: R.auth(), "Content-Type": "text/plain" },
        body: body
      });
    }).catch(function () {});
  }

  function flush(force) {
    var now = Date.now();
    if (!force && now - lastPost < 40) return;
    if (accX === 0 && accY === 0 && !force) return;
    var dx = accX;
    var dy = accY;
    accX = 0;
    accY = 0;
    lastPost = now;
    postMouse(dx, dy, buttons);
  }

  function addDelta(dx, dy) {
    accX += dx;
    accY += -dy;
    flush(false);
  }

  function canvasCaptured() {
    return dragging || document.pointerLockElement === cv || buttons !== 0;
  }

  function releaseCapture() {
    if (!canvasCaptured()) return;
    if (document.pointerLockElement === cv && document.exitPointerLock) {
      document.exitPointerLock();
    }
    dragging = false;
    buttons = 0;
    flush(true);
  }

  if (cv) {
    cv.addEventListener("click", function () {
      if (cv.focus) cv.focus();
      if (cv.requestPointerLock) cv.requestPointerLock();
    });
    cv.addEventListener("contextmenu", function (e) {
      e.preventDefault();
    });
    cv.addEventListener("mousedown", function (e) {
      if (cv.focus) cv.focus();
      dragging = true;
      lastX = e.clientX;
      lastY = e.clientY;
      if (e.button === 0) buttons |= 1;
      if (e.button === 2) buttons |= 2;
      if (e.button === 1) buttons |= 4;
      flush(true);
    });
    window.addEventListener("mouseup", function (e) {
      var had = canvasCaptured();
      if (e.button === 0) buttons &= ~1;
      if (e.button === 2) buttons &= ~2;
      if (e.button === 1) buttons &= ~4;
      dragging = false;
      if (had) flush(true);
    });
    window.addEventListener("mousemove", function (e) {
      var locked = document.pointerLockElement === cv;
      if (!locked && !dragging) return;
      var dx = locked ? e.movementX : e.clientX - lastX;
      var dy = locked ? e.movementY : e.clientY - lastY;
      lastX = e.clientX;
      lastY = e.clientY;
      addDelta(dx || 0, dy || 0);
    });
    window.addEventListener("keydown", function (e) {
      if (e.key === "Escape") releaseCapture();
    });
    window.addEventListener("blur", releaseCapture);
    setInterval(function () { flush(false); }, 40);
  }

  var image = document.getElementById("f-image");
  if (image) {
    image.addEventListener("change", function () {
      var t = image.value;
      var ram = document.getElementById("f-ram");
      var cpu = document.getElementById("f-cpu");
      var disk = document.getElementById("f-disk");
      var ramN = R.num("f-ram", 0);
      var cpuN = R.num("f-cpu", 0);
      if (ram) {
        if (t === "windows_iso" && ramN <= 2048) ram.value = "4096";
        if (t === "linux_iso" && ramN == 4096) ram.value = "2048";
      }
      if (cpu) {
        if (t === "windows_iso" && cpuN <= 1) cpu.value = "2";
        if (t === "linux_iso" && cpuN == 2) cpu.value = "1";
      }
      if (t === "windows_iso" && disk && R.num("f-disk", 0) < 40960) disk.value = "40960";
    });
  }

  var createBtn = document.getElementById("btn-create");
  if (createBtn) {
    createBtn.addEventListener("click", function (e) {
      var typ = (document.getElementById("f-image") || {}).value || "none";
      if (typ !== "windows_iso") return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (R.isUp()) return;
      var disk = R.num("f-disk", 40960);
      var ram = R.num("f-ram", 4096);
      var cpu = R.num("f-cpu", 2);
      var path = "/perc/guests/1/windows/" + disk + "/" + ram + "/" + cpu;
      R.setS("Choosing windows_iso…");
      R.api("POST", path).then(function (res) {
        return res.text().then(function (t) {
          R.setS(res.ok ? "Choice accepted" : ("Refused (" + res.status + ") " + t));
          return R.loadSpare();
        });
      }).catch(function () {
        R.setS("Create dropped");
      });
    }, true);
  }

  function go(page) {
    if (R.show) R.show(page);
    else {
      var btn = document.querySelector('nav [data-go="' + page + '"]');
      if (btn) btn.click();
    }
  }

  function bindTabs(attr, panelAttr) {
    document.querySelectorAll("[" + attr + "]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var name = btn.getAttribute(attr);
        var root = btn.parentNode && btn.parentNode.parentNode;
        if (!root) return;
        root.querySelectorAll("[" + attr + "]").forEach(function (el) {
          el.classList.toggle("on", el.getAttribute(attr) === name);
        });
        root.querySelectorAll("[" + panelAttr + "]").forEach(function (el) {
          el.classList.toggle("on", el.getAttribute(panelAttr) === name);
        });
      });
    });
  }
  bindTabs("data-sub", "data-subpg");
  bindTabs("data-asub", "data-asubpg");

  var createBox = document.getElementById("create-form");
  var createToggle = document.getElementById("btn-toggle-create");
  function openCreate() {
    go("guests");
    if (createBox) createBox.hidden = false;
  }
  if (createToggle && createBox) {
    createToggle.addEventListener("click", function () {
      createBox.hidden = !createBox.hidden;
    });
  }
  document.querySelectorAll("[data-jump]").forEach(function (btn) {
    btn.addEventListener("click", function () {
      var dest = btn.getAttribute("data-jump");
      if (dest === "create") openCreate();
      else go(dest);
    });
  });

  var drop = document.getElementById("iso-drop");
  var file = document.getElementById("f-file");
  if (drop && file) {
    function mark(on) { drop.classList.toggle("over", !!on); }
    drop.addEventListener("dragover", function (e) {
      e.preventDefault();
      mark(true);
    });
    drop.addEventListener("dragleave", function (e) {
      if (!drop.contains(e.relatedTarget)) mark(false);
    });
    drop.addEventListener("drop", function (e) {
      e.preventDefault();
      mark(false);
      var files = e.dataTransfer && e.dataTransfer.files;
      if (!files || !files.length) return;
      var assigned = false;
      try {
        var dt = new DataTransfer();
        dt.items.add(files[0]);
        file.files = dt.files;
        assigned = !!(file.files && file.files.length > 0);
      } catch (err) {
        assigned = false;
      }
      var note = drop.querySelector(".empty");
      if (note) note.textContent = assigned ? files[0].name : "Drop blocked — use Choose File.";
    });
    file.addEventListener("change", function () {
      var note = drop.querySelector(".empty");
      if (note) note.textContent = (file.files && file.files[0] && file.files[0].name) || "Drop an ISO or choose a file.";
    });
    var clearBtn = document.getElementById("btn-clr");
    if (clearBtn) {
      clearBtn.addEventListener("click", function () {
        if (file.files && file.files.length) return;
        var note = drop.querySelector(".empty");
        if (note) note.textContent = "Drop an ISO or choose a file.";
      });
    }
  }

  var navVms = document.getElementById("nav-vms");
  var navCount = document.getElementById("nav-count");
  R.onSpare = function (b) {
    var vms = ((b && b.guests) || []).filter(function (vm) { return vm.act !== "ISO"; });
    if (navCount) navCount.textContent = String(vms.length);
    if (!navVms) return;
    navVms.textContent = "";
    vms.forEach(function (vm) {
      var row = document.createElement("button");
      row.type = "button";
      var dot = document.createElement("span");
      var st = String(vm.state || "").toLowerCase();
      var dotCls = "nav-dot";
      if (vm.paused) dotCls += " wn";
      else if (st === "running") dotCls += " run";
      dot.className = dotCls;
      var host = vm.agent && vm.agent.hostname;
      var kind = vm.image_type || vm.name || "guest";
      var size = vm.disk_mib ? (" " + Math.round(vm.disk_mib / 1024) + "G") : "";
      var text = host || ("#" + vm.id + " " + kind + size);
      var label = document.createElement("span");
      label.textContent = text;
      row.title = text;
      row.appendChild(dot);
      row.appendChild(label);
      row.addEventListener("click", function () { go("guests"); });
      navVms.appendChild(row);
    });
  };
  R.syncOverview = function () {
    var pairs = [
      ["host-addr-using", "ov-addr"],
      ["port-roles-line", "ov-ports"],
      ["op-line", "ov-op"],
      ["cert-line", "ov-cert"],
      ["fw-line", "ov-fw"]
    ];
    pairs.forEach(function (pair) {
      var src = document.getElementById(pair[0]);
      var dst = document.getElementById(pair[1]);
      if (src && dst) dst.textContent = src.textContent;
    });
  };
  R.syncOverview();
  if (R.getSpare && R.getSpare()) R.onSpare(R.getSpare());

  var topLogin = document.getElementById("btn-top-login");
  var workspace = document.querySelector(".workspace");
  var strip = document.querySelector(".strip");
  var loginBar = document.getElementById("login-bar");
  if (!loginBar && workspace) {
    loginBar = document.createElement("div");
    loginBar.id = "login-bar";
    loginBar.hidden = true;
    var nameLab = document.createElement("label");
    nameLab.textContent = "Operator";
    var nameIn = document.createElement("input");
    nameIn.id = "login-name";
    nameIn.maxLength = 32;
    nameIn.autocomplete = "username";
    nameLab.appendChild(nameIn);
    var passLab = document.createElement("label");
    passLab.textContent = "Password";
    var passIn = document.createElement("input");
    passIn.id = "login-pass";
    passIn.maxLength = 64;
    passIn.type = "password";
    passIn.autocomplete = "current-password";
    passLab.appendChild(passIn);
    var goBtn = document.createElement("button");
    goBtn.type = "button";
    goBtn.className = "pri";
    goBtn.id = "btn-login-go";
    goBtn.textContent = "Sign in";
    loginBar.appendChild(nameLab);
    loginBar.appendChild(passLab);
    loginBar.appendChild(goBtn);
    if (strip && strip.nextSibling) workspace.insertBefore(loginBar, strip.nextSibling);
    else workspace.appendChild(loginBar);
  }
  function submitLogin() {
    var nameEl = document.getElementById("login-name");
    var passEl = document.getElementById("login-pass");
    if (R.login) R.login(nameEl ? nameEl.value : "", passEl ? passEl.value : "");
  }
  var goBtnEl = document.getElementById("btn-login-go");
  if (goBtnEl) goBtnEl.addEventListener("click", submitLogin);
  ["login-name", "login-pass"].forEach(function (id) {
    var el = document.getElementById(id);
    if (!el) return;
    el.addEventListener("keydown", function (e) {
      if (e.key === "Enter") {
        e.preventDefault();
        submitLogin();
      }
    });
  });
  if (topLogin) {
    topLogin.addEventListener("click", function () {
      if (loginBar) loginBar.hidden = false;
      if (loginBar && loginBar.scrollIntoView) loginBar.scrollIntoView({ block: "nearest" });
      var nameEl = document.getElementById("login-name");
      var passEl = document.getElementById("login-pass");
      if (nameEl && !nameEl.value && nameEl.focus) nameEl.focus();
      else if (passEl && passEl.focus) passEl.focus();
    });
  }
  var opName = "";
  var opSet = false;
  var opLoaded = false;
  var authOk = null;
  function syncLoginBar() {
    var bar = document.getElementById("login-bar");
    var btn = document.getElementById("btn-top-login");
    var show = authOk === false && opSet === true;
    if (authOk === false && opLoaded && !opSet) show = false;
    if (bar) bar.hidden = !show;
    if (btn) btn.hidden = !show;
    if (authOk === true) {
      var passEl = document.getElementById("login-pass");
      if (passEl) passEl.value = "";
    }
    if (show) {
      var nameEl = document.getElementById("login-name");
      if (nameEl && !nameEl.value && opName) nameEl.value = opName;
    }
  }
  R.onOp = function (j) {
    opLoaded = true;
    opSet = !!(j && j.set);
    opName = opSet && j.name ? String(j.name) : "";
    syncLoginBar();
  };
  R.onAuth = function (ok) {
    authOk = !!ok;
    syncLoginBar();
  };
  if (R.getOp && R.getOp()) R.onOp(R.getOp());
  if (R.getAuth && R.getAuth() !== null) R.onAuth(R.getAuth());

  // C16: disk and controller health from iDRAC Redfish.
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
})();

// B17 CPU pinning and NUMA placement.
(function () {
  var R = window.__raynu;
  if (!R || !R.api) return;
  var list = document.getElementById("spare-list");
  var hw = document.getElementById("hw-sum");
  var topo = null, topoKey = "", inflight = null, lastPoll = 0;
  var drawer = null, edit = null;

  var WHY = {
    running: "Stop the guest first.",
    template: "This disk is a template.",
    cloning: "This disk is being cloned.",
    nodisk: "This disk is no longer listed.",
    badnode: "That NUMA node does not exist.",
    emptynode: "That NUMA node has no usable cores.",
    nocores: "Select at least one core.",
    offline: "A selected core is offline.",
    watchdog: "The watchdog core is reserved.",
    pinfull: "All 16 pin slots are in use.",
    snapshotting: "A snapshot job is running for this disk."
  };

  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text != null) n.textContent = text;
    return n;
  }
  function btn(cls, text, fn) {
    var b = el("button", cls, text);
    b.type = "button";
    b.addEventListener("click", fn);
    return b;
  }
  function page() {
    var p = document.querySelector(".pg.on");
    return p ? p.getAttribute("data-pg") : "";
  }
  function offOf(vm) {
    var m = String(vm.boot || "").match(/\/disk\/(\d+)\//);
    if (m) return m[1];
    return vm.id === 1 ? "0" : "";
  }
  function locked(vm) { return !!(vm.stop || vm.paused || vm.template || vm.cloning); }
  function parse(pin) {
    var p = String(pin || "auto").split(":");
    if (p[0] === "numa") return { mode: "numa", node: Number(p[1]), cores: [] };
    if (p[0] === "cores") return { mode: "cores", node: 0, cores: p[1].split(",").map(Number) };
    return { mode: "auto", node: 0, cores: [] };
  }
  function ranges(cs) {
    var out = [], i = 0;
    while (i < cs.length) {
      var j = i;
      while (j + 1 < cs.length && cs[j + 1] === cs[j] + 1) j++;
      out.push(j > i + 1 ? cs[i] + "–" + cs[j] : (j > i ? cs[i] + "," + cs[j] : String(cs[i])));
      i = j + 1;
    }
    return out.join(",");
  }
  function pinText(pin) {
    var p = parse(pin);
    if (p.mode === "numa") return "NUMA " + p.node;
    if (p.mode === "cores") return "Cores " + ranges(p.cores);
    return "";
  }
  function gib(mib) { return mib ? Math.round(mib / 1024) + " GiB" : "RAM unknown"; }
  function coresOn(node) {
    return ((topo && topo.cores) || []).filter(function (c) { return c.numa === node; });
  }
  function usable(node) {
    return coresOn(node).filter(function (c) { return !c.watchdog; }).map(function (c) { return c.core; });
  }
  function nodeName(node) {
    var cs = coresOn(node.id), pk = [];
    cs.forEach(function (c) { if (pk.indexOf(c.package) < 0) pk.push(c.package); });
    return "Node " + node.id + (pk.length === 1 ? " · Socket " + pk[0] : "");
  }
  function guests() { var b = R.getSpare && R.getSpare(); return (b && b.guests) || []; }
  function findVm(off) {
    return guests().filter(function (vm) { return vm.act !== "ISO" && offOf(vm) === off; })[0];
  }
  function unitName(u) {
    var vm = u.off != null ? findVm(String(u.off)) : null;
    var who = vm ? ((vm.agent && vm.agent.hostname) || "#" + vm.id) : "slot " + u.slot;
    return who + " v" + u.vcpu + (u.paused ? " (paused)" : "");
  }

  // ---- Overview grid ----
  var grid = null, gridBody = null;
  if (hw && hw.parentNode) {
    grid = el("div", "pin-grid");
    grid.hidden = true;
    grid.appendChild(el("h3", "", "CPU & NUMA Placement"));
    gridBody = el("div", "pin-nodes");
    grid.appendChild(gridBody);
    var ports = document.getElementById("ports");
    hw.parentNode.insertBefore(grid, ports || null);
  }
  function paintGrid() {
    if (!grid || !topo) return;
    gridBody.textContent = "";
    (topo.nodes || []).forEach(function (n) {
      var box = el("div", "pin-node");
      box.appendChild(el("div", "pin-node-h", nodeName(n) + " · " + gib(n.ram_mib)));
      var cells = el("div", "pin-cells");
      coresOn(n.id).forEach(function (c) {
        var us = c.units || [];
        var cls = "pin-cell" + (c.watchdog ? " wd" : us.length ? (us.every(function (u) { return u.paused; }) ? " paused" : " busy") : "");
        var cell = el("div", cls);
        cell.appendChild(el("b", "", "c" + c.core));
        var what = c.watchdog ? "watchdog" : us.length ? us.map(unitName).join(", ") : "idle";
        cell.appendChild(el("span", "", what));
        cell.title = "Core " + c.core + " · APIC " + c.apic_id + " · " + what;
        cells.appendChild(cell);
      });
      box.appendChild(cells);
      gridBody.appendChild(box);
    });
    grid.hidden = false;
  }

  function poll(force) {
    var pg = page();
    if (inflight) return inflight;
    if (R.isUp() || R.getAuth() === false) return Promise.resolve();
    if (pg !== "overview" && pg !== "guests") return Promise.resolve();
    if (!force && Date.now() - lastPoll < 3500) return Promise.resolve();
    lastPoll = Date.now();
    inflight = R.api("GET", "/perc/topology").then(function (r) {
      return r.ok ? r.text() : "";
    }).then(function (t) {
      if (!t || t === topoKey) return;
      topo = JSON.parse(t);
      topoKey = t;
      paintGrid();
    }).catch(function () {}).then(function () { inflight = null; });
    return inflight;
  }

  // ---- Drawer ----
  function choice(type, name, value, text, on, fn) {
    var lab = el("label", "pin-opt");
    var i = el("input");
    i.type = type;
    i.name = name;
    i.value = value;
    i.checked = on;
    i.setAttribute("data-k", name + value);
    i.addEventListener("change", function () { say(""); fn(i.checked); });
    lab.appendChild(i);
    lab.appendChild(el("span", "", text));
    return lab;
  }
  function close() {
    if (drawer && drawer.parentNode) drawer.parentNode.removeChild(drawer);
    drawer = null;
    edit = null;
  }
  function say(msg) {
    var m = drawer && drawer.querySelector(".pin-msg");
    if (m) m.textContent = msg;
  }
  function send(method, body) {
    if (!edit || R.isUp()) return;
    var cur = edit;
    say("Saving…");
    R.api(method, "/perc/pin/" + cur.off, body ? JSON.stringify(body) : undefined).then(function (r) {
      return r.json().catch(function () { return {}; }).then(function (j) {
        if (r.ok && j.ok) {
          R.setS("Guest " + cur.id + " placement: " + (pinText(j.pin) || "Auto") + " from the next Start");
          if (edit === cur) close();
          return R.loadSpare();
        }
        var why = WHY[j.reason] || ("Refused (" + r.status + ") " + (j.reason || ""));
        R.setS("Pin refused: " + why);
        if (edit === cur) say(why);
      });
    }).catch(function () { if (edit === cur) say("The host did not answer."); });
  }
  function excludesCore0() {
    if (edit.mode === "numa") return usable(edit.node).indexOf(0) < 0;
    return edit.mode === "cores" && edit.cores.length > 0 && edit.cores.indexOf(0) < 0;
  }
  function hint() {
    var h = drawer.querySelector(".pin-hint");
    h.textContent = excludesCore0()
      ? "Host core 0 always runs one vCPU. If no other guest can take that place, one vCPU of this guest stays on core 0."
      : "Applies from the next Start.";
    var gone = edit.mode === "cores" ? edit.gone || [] : [];
    if (gone.length) {
      h.textContent = (gone.length > 1 ? "Saved cores " + ranges(gone) + " are" : "Saved core " + gone[0] + " is") +
        " unavailable on this boot and will be dropped when you save. " + h.textContent;
    }
  }
  function build() {
    drawer.textContent = "";
    var head = el("div", "pin-head");
    head.appendChild(el("h3", "", "CPU placement · Guest " + edit.id));
    var x = btn("ghost", "×", close);
    x.setAttribute("aria-label", "Close");
    head.appendChild(x);
    drawer.appendChild(head);
    if (!topo) { drawer.appendChild(el("p", "note", "Loading topology…")); return; }

    var modes = el("div", "pin-modes");
    [["auto", "Auto (NUMA-aware)"], ["numa", "Socket / NUMA Node"], ["cores", "Explicit Cores"]].forEach(function (m) {
      modes.appendChild(choice("radio", "pin-mode", m[0], m[1], edit.mode === m[0], function () {
        edit.mode = m[0];
        build();
        refocus("pin-mode" + m[0]);
      }));
    });
    drawer.appendChild(modes);

    if (edit.mode === "auto") {
      drawer.appendChild(el("p", "note", "Places vCPUs on the socket that holds this guest's memory when it has free cores."));
    } else if (edit.mode === "numa") {
      var nodes = el("div", "pin-nodes");
      topo.nodes.forEach(function (n) {
        var cs = usable(n.id);
        var o = choice("radio", "pin-node", n.id, nodeName(n) + " — " + (cs.length ? "cores " + ranges(cs) : "no usable cores") + " · " + gib(n.ram_mib), edit.node === n.id, function () {
          edit.node = n.id;
          hint();
        });
        o.className += " pin-card";
        o.firstChild.disabled = !cs.length;
        nodes.appendChild(o);
      });
      drawer.appendChild(nodes);
    } else {
      var groups = el("div", "pin-nodes");
      topo.nodes.forEach(function (n) {
        var box = el("div", "pin-node");
        box.appendChild(el("div", "pin-node-h", nodeName(n)));
        var cells = el("div", "pin-cells");
        coresOn(n.id).forEach(function (c) {
          var o = choice("checkbox", "pin-core", c.core, "c" + c.core + (c.watchdog ? " watchdog" : ""), !c.watchdog && edit.cores.indexOf(c.core) >= 0, function (on) {
            edit.cores = edit.cores.filter(function (k) { return k !== c.core; });
            if (on) edit.cores.push(c.core);
            edit.cores.sort(function (a, b) { return a - b; });
            hint();
          });
          o.className += " pin-pick";
          if (c.watchdog) {
            o.firstChild.disabled = true;
            o.className += " wd";
            o.title = "Reserved for the host watchdog";
          }
          cells.appendChild(o);
        });
        box.appendChild(cells);
        groups.appendChild(box);
      });
      drawer.appendChild(groups);
    }
    drawer.appendChild(el("p", "note pin-hint"));
    hint();
    var bar = el("div", "toolbar pin-bar");
    bar.appendChild(btn("pri", "Save", function () {
      if (edit.mode === "cores" && !edit.cores.length) { say(WHY.nocores); return; }
      send("POST", edit.mode === "numa" ? { mode: "numa", node: edit.node }
        : edit.mode === "cores" ? { mode: "cores", cores: edit.cores } : { mode: "auto" });
    }));
    bar.appendChild(btn("ghost", "Reset to Auto", function () { send("DELETE"); }));
    var msg = el("span", "pin-msg");
    msg.setAttribute("role", "status");
    bar.appendChild(msg);
    drawer.appendChild(bar);
  }
  function refocus(k) {
    if (!drawer || !k) return;
    var all = drawer.querySelectorAll("[data-k]");
    for (var i = 0; i < all.length; i++) if (all[i].getAttribute("data-k") === k) all[i].focus();
  }
  function open(vm) {
    var off = offOf(vm);
    var same = edit && edit.off === off;
    close();
    if (same) return;
    edit = parse(vm.pin);
    edit.off = off;
    edit.id = vm.id;
    drawer = el("div", "pin-drawer");
    drawer.setAttribute("role", "group");
    drawer.setAttribute("aria-label", "CPU placement for guest " + vm.id);
    var cur = edit, ready = false;
    function fill() {
      if (edit !== cur || ready) return;
      if (topo) {
        ready = true;
        if (cur.mode !== "numa") {
          var first = topo.nodes.filter(function (n) { return usable(n.id).length; })[0];
          if (first) cur.node = first.id;
        }
        if (cur.mode === "cores") {
          // A saved core with no checkbox here could not be cleared.
          var ok = (topo.cores || []).filter(function (c) { return !c.watchdog; }).map(function (c) { return c.core; });
          cur.gone = cur.cores.filter(function (c) { return ok.indexOf(c) < 0; });
          cur.cores = cur.cores.filter(function (c) { return ok.indexOf(c) >= 0; });
        }
      }
      build();
    }
    fill();
    attach();
    poll(true).then(function () {
      if (edit !== cur || ready) return;
      if (topo) fill();
      else drawer.lastChild.textContent = "Topology is unavailable.";
    });
  }
  function attach() {
    if (!drawer || !list) return;
    var vm = findVm(edit.off);
    if (!vm || locked(vm)) { close(); return; }
    var row = list.querySelector('[data-pin="' + edit.off + '"]');
    if (row && row.nextSibling !== drawer) list.insertBefore(drawer, row.nextSibling);
  }

  // The guest list is rebuilt on every poll. Remember the focused control
  // so the drawer can take focus back after it is reattached.
  var focusKey = "";
  document.addEventListener("focusin", function (e) {
    focusKey = (drawer && drawer.contains(e.target) && e.target.getAttribute("data-k")) || "";
  });
  document.addEventListener("pointerdown", function (e) {
    if (!drawer || !drawer.contains(e.target)) focusKey = "";
  });

  function decorate(b) {
    if (!list) return;
    var g = (b && b.guests) || [];
    var rows = list.querySelectorAll(":scope > .row");
    if (rows.length !== g.length) return;
    g.forEach(function (vm, i) {
      var row = rows[i];
      if (vm.act === "ISO" || vm.pin == null || offOf(vm) === "" || row.hasAttribute("data-pin")) return;
      row.setAttribute("data-pin", offOf(vm));
      var st = row.querySelector(".st"), acts = row.querySelector(".acts");
      var text = pinText(vm.pin);
      var live = vm.placement && !vm.paused ? (vm.placement.cores || []) : [];
      if (st && (text || live.length)) {
        var parts = [];
        if (text) parts.push(text);
        if (live.length) {
          var uniq = live.filter(function (c, k) { return live.indexOf(c) === k; });
          parts.push("on " + uniq.map(function (c) { return "c" + c; }).join(","));
        }
        var badge = el("span", "pin-badge" + (text ? " set" : ""), parts.join(" · "));
        var rn = vm.placement && vm.placement.ram_numa;
        badge.title = "Placement: " + (text || "Auto") + (rn != null ? " · RAM on node " + rn : "");
        st.parentNode.appendChild(badge);
      }
      if (acts) {
        var b2 = btn("ghost", "Pin / NUMA", function () { open(vm); });
        b2.disabled = locked(vm);
        acts.appendChild(b2);
      }
    });
    var k = focusKey;
    attach();
    if (k && document.activeElement === document.body) refocus(k);
  }

  var prev = R.onSpare;
  R.onSpare = function (b) {
    if (prev) prev(b);
    decorate(b);
    // Hostnames come from the guest list, so repaint even when the
    // topology text is unchanged.
    if (topo && page() === "overview") paintGrid();
    poll(false);
  };
  document.querySelectorAll("[data-go],[data-jump]").forEach(function (n) {
    n.addEventListener("click", function () {
      setTimeout(function () {
        if (topo && page() === "overview") paintGrid();
        poll(true);
      }, 0);
    });
  });
  if (R.getSpare && R.getSpare()) { decorate(R.getSpare()); poll(true); }
})();

// B18 per-guest quotas and resource metering.
(function () {
  var R = window.__raynu;
  if (!R || !R.api) return;
  var list = document.getElementById("spare-list");
  var overview = document.querySelector('[data-pg="overview"]');
  var data = null, inflight = false, lastPoll = 0;
  var drawer = null, edit = null;

  var FIELDS = [
    ["cpu_pct", "CPU cap %", 10, 100],
    ["disk_iops", "Disk IOPS", 10, 100000],
    ["disk_mbps", "Disk MiB/s", 1, 2000],
    ["net_mbps", "Network Mbps", 1, 10000],
    ["ram_cap_mib", "RAM cap MiB", 2048, 16384]
  ];
  var WHY = {
    template: "This disk is a template. Clear the template flag first.",
    cloning: "This disk is being cloned. Try again when the clone ends.",
    nodisk: "This disk is no longer listed.",
    quotafull: "All 16 quota slots are in use. Clear another guest's quotas first.",
    ram_exceeds_cap: "This guest is running with more RAM than that cap. Stop it first or raise the cap.",
    ram_cap: "The guest's RAM is above its RAM cap.",
    snapshotting: "A snapshot job is running for this disk."
  };
  FIELDS.forEach(function (f) {
    WHY[f[0]] = f[1] + " must be " + f[2] + " to " + f[3] + ", or 0 for unlimited.";
  });

  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text != null) n.textContent = text;
    return n;
  }
  function btn(cls, text, fn, key) {
    var b = el("button", cls, text);
    b.type = "button";
    if (key) b.setAttribute("data-q", key);
    b.addEventListener("click", fn);
    return b;
  }
  function page() {
    var p = document.querySelector(".pg.on");
    return p ? p.getAttribute("data-pg") : "";
  }
  function offOf(vm) {
    var m = String(vm.boot || "").match(/\/disk\/(\d+)\//);
    if (m) return m[1];
    return vm.id === 1 ? "0" : "";
  }
  function locked(vm) { return !!(vm.template || vm.cloning); }
  function guests() { var b = R.getSpare && R.getSpare(); return (b && b.guests) || []; }
  function findVm(off) {
    return guests().filter(function (vm) { return vm.act !== "ISO" && offOf(vm) === off; })[0];
  }
  function meterOf(off) {
    return ((data && data.guests) || []).filter(function (g) { return String(g.off) === off; })[0];
  }
  function nameOf(off) {
    var vm = findVm(off);
    if (!vm) return "@" + Math.round(Number(off) / 1048576) + " MiB";
    var host = vm.agent && vm.agent.hostname;
    return "#" + vm.id + " " + (host || vm.image_type || "guest");
  }
  function ramText(mib) { return mib % 1024 === 0 ? (mib / 1024) + "G" : mib + "M"; }
  function pill(q) {
    var p = [];
    if (!q) return "";
    if (q.cpu_pct) p.push("CPU " + q.cpu_pct + "%");
    if (q.disk_iops) p.push(q.disk_iops + " IOPS");
    if (q.disk_mbps) p.push("Disk " + q.disk_mbps + "M");
    if (q.net_mbps) p.push("Net " + q.net_mbps + "M");
    if (q.ram_cap_mib) p.push("RAM " + ramText(q.ram_cap_mib));
    return p.join(" · ");
  }
  function pillTitle(q) {
    return FIELDS.filter(function (f) { return q[f[0]]; }).map(function (f) { return f[1] + ": " + q[f[0]]; }).join(", ");
  }
  function bytes(n) {
    var u = ["B", "KiB", "MiB", "GiB", "TiB"], i = 0;
    n = n || 0;
    while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
    return (i && n < 100 ? n.toFixed(1) : Math.round(n)) + " " + u[i];
  }
  function count(n) {
    n = n || 0;
    if (n >= 1e9) return (n / 1e9).toFixed(1) + "G";
    if (n >= 1e6) return (n / 1e6).toFixed(1) + "M";
    if (n >= 1e4) return (n / 1e3).toFixed(1) + "k";
    return String(n);
  }
  function dur(s) {
    s = Math.floor(s || 0);
    if (s < 60) return s + "s";
    if (s < 3600) return Math.floor(s / 60) + "m " + (s % 60) + "s";
    return Math.floor(s / 3600) + "h " + Math.floor((s % 3600) / 60) + "m";
  }
  function hours(ms) { return ((ms || 0) / 3600000).toFixed(2); }
  function throttle(m) {
    var p = [];
    if (m.cpu_throttle_events) p.push("CPU " + dur(m.cpu_throttled_ms / 1000));
    if (m.disk_throttled) p.push("Disk " + count(m.disk_throttled));
    if (m.net_throttled) p.push("Net " + count(m.net_throttled));
    return p.join(" · ") || "None";
  }

  // ---- Overview card ----
  var card = null, cardBody = null, cardNote = null;
  if (overview) {
    card = el("div", "panel q-card");
    card.id = "q-metering";
    card.hidden = true;
    var head = el("div", "q-head");
    head.appendChild(el("h3", "", "Resource Metering (FinOps)"));
    cardNote = el("span", "q-sub");
    head.appendChild(cardNote);
    card.appendChild(head);
    cardBody = el("div", "q-scroll");
    card.appendChild(cardBody);
    overview.appendChild(card);
  }
  function cells(tr, m, ram) {
    [dur(m.uptime_s), hours(m.run_ms), ram ? ramText(ram) : "–", hours(m.gib_ms),
      count(m.disk_rd_ops + m.disk_wr_ops) + " ops · " + bytes(m.disk_rd_bytes + m.disk_wr_bytes),
      bytes(m.net_tx_bytes) + " / " + bytes(m.net_rx_bytes), throttle(m)
    ].forEach(function (t) { tr.appendChild(el("td", "", t)); });
  }
  function paintCard() {
    if (!card || !data) return;
    cardNote.textContent = "Since host boot, " + dur(data.host_uptime_s) + " ago";
    cardBody.textContent = "";
    var rows = data.guests || [];
    if (!rows.length) {
      cardBody.appendChild(el("p", "empty", "No guest disks to meter yet."));
      card.hidden = false;
      return;
    }
    var t = el("table", "q-table"), hr = el("tr");
    ["Guest", "Uptime", "CPU hours", "RAM", "GiB-hours", "Disk I/O", "Net TX / RX", "Throttled"].forEach(function (h) {
      hr.appendChild(el("th", "", h));
    });
    var th = el("thead"); th.appendChild(hr); t.appendChild(th);
    var tb = el("tbody");
    rows.forEach(function (g) {
      var tr = el("tr"), who = el("td");
      who.appendChild(el("span", "nav-dot" + (g.running ? " run" : "")));
      who.appendChild(el("span", "", nameOf(String(g.off))));
      who.title = g.running ? "Running" : "Stopped";
      tr.appendChild(who);
      cells(tr, g.total || {}, (g.total || {}).ram_mib);
      tb.appendChild(tr);
    });
    t.appendChild(tb);
    var tf = el("tfoot"), fr = el("tr");
    fr.appendChild(el("td", "", "All guests"));
    cells(fr, data.totals || {}, (data.totals || {}).ram_mib);
    tf.appendChild(fr); t.appendChild(tf);
    cardBody.appendChild(t);
    card.hidden = false;
  }

  function poll(force) {
    var pg = page();
    if (inflight || R.isUp() || R.getAuth() === false) return;
    if (pg !== "overview" && pg !== "guests") return;
    if (!force && Date.now() - lastPoll < 3600) return;
    lastPoll = Date.now();
    inflight = true;
    R.api("GET", "/perc/metering").then(function (r) {
      return r.ok ? r.json() : null;
    }).then(function (j) {
      if (!j || !j.ok) return;
      data = j;
      paintCard();
      paintStrip();
    }).catch(function () {}).then(function () { inflight = false; });
  }

  // ---- Drawer ----
  function paintStrip() {
    var s = drawer && drawer.querySelector(".q-strip");
    if (!s) return;
    s.textContent = "";
    var g = meterOf(edit.off);
    if (!g) { s.appendChild(el("span", "q-sub", "Waiting for metering data…")); return; }
    var m = g.live || g.total || {};
    s.appendChild(el("span", "q-scope", g.live ? "This run" : "Since host boot"));
    [["Uptime", dur(m.uptime_s)],
      ["CPU", dur(m.run_ms / 1000)],
      ["RAM", m.ram_mib ? m.ram_mib + " MiB" : "–"],
      ["Disk R/W", bytes(m.disk_rd_bytes) + " / " + bytes(m.disk_wr_bytes)],
      ["Disk ops", count(m.disk_rd_ops + m.disk_wr_ops)],
      ["Net TX/RX", bytes(m.net_tx_bytes) + " / " + bytes(m.net_rx_bytes)],
      ["Throttled", throttle(m)]
    ].forEach(function (c) {
      var d = el("div", "q-stat");
      d.appendChild(el("b", "", c[0]));
      d.appendChild(el("span", "", c[1]));
      s.appendChild(d);
    });
  }
  function close() {
    if (drawer && drawer.parentNode) drawer.parentNode.removeChild(drawer);
    drawer = null;
    edit = null;
    focusKey = "";
  }
  function say(msg, ok) {
    var m = drawer && drawer.querySelector(".q-msg");
    if (!m) return;
    m.textContent = msg;
    m.className = "q-msg" + (ok ? " ok" : "");
  }
  function fill(q) {
    FIELDS.forEach(function (f) { edit.inputs[f[0]].value = q && q[f[0]] ? String(q[f[0]]) : ""; });
  }
  function busy(on) {
    edit.busy = on;
    edit.save.disabled = on;
    edit.clear.disabled = on;
  }
  function send(method, body) {
    if (!edit || edit.busy) return;
    if (R.isUp()) { say("Wait for the ISO upload to finish."); return; }
    var cur = edit;
    busy(true);
    say("Saving…", true);
    R.api(method, "/perc/quota/" + cur.off, body ? JSON.stringify(body) : undefined).then(function (r) {
      return r.json().catch(function () { return {}; }).then(function (j) {
        if (edit === cur) busy(false);
        if (r.ok && j.ok) {
          var text = pill(j.quota);
          var done = text ? (j.live ? "Saved and applied to the running guest." : "Saved for the next Start.") : "All limits cleared.";
          R.setS("Guest " + cur.id + " quotas: " + (text || "unlimited"));
          if (edit === cur) { fill(j.quota); say(done, true); }
          return R.loadSpare();
        }
        var why = WHY[j.reason] || (r.status === 401 ? "Sign in again to change quotas." : "The host refused these limits (" + (j.reason || r.status) + ").");
        if (edit === cur) say(why);
      });
    }).catch(function () {
      if (edit === cur) { busy(false); say("The host did not answer. Try again."); }
    });
  }
  function save() {
    var body = {};
    for (var i = 0; i < FIELDS.length; i++) {
      var f = FIELDS[i], inp = edit.inputs[f[0]], raw = inp.value.trim();
      var v = raw === "" ? 0 : Number(raw);
      var bad = (inp.validity && inp.validity.badInput) || !/^\d*$/.test(raw) || (v !== 0 && (v < f[2] || v > f[3]));
      inp.setAttribute("aria-invalid", bad ? "true" : "false");
      if (bad) { say(WHY[f[0]]); inp.focus(); return; }
      body[f[0]] = v;
    }
    send("POST", body);
  }
  function hint(vm) {
    var h = drawer.querySelector(".q-hint");
    var ram = vm.ram_mib || 2048;
    var text = (vm.stop ? "Changes apply to this running guest at once. " : "Limits apply from the next Start. ") +
      "Leave a field empty for unlimited. This guest uses " + ram + " MiB RAM.";
    var cap = vm.quota && vm.quota.ram_cap_mib;
    if (!vm.stop && cap && ram > cap) text += " Start is refused until the RAM cap is at least " + ram + ".";
    h.textContent = text;
  }
  function open(vm) {
    var off = offOf(vm);
    var same = edit && edit.off === off;
    close();
    if (same) return;
    edit = { off: off, id: vm.id, inputs: {}, busy: false };
    drawer = el("div", "q-drawer");
    drawer.setAttribute("role", "group");
    drawer.setAttribute("aria-label", "Quotas for guest " + vm.id);
    var head = el("div", "q-head");
    head.appendChild(el("h3", "", "Resource quotas · Guest " + vm.id));
    var x = btn("ghost", "×", close, "x");
    x.setAttribute("aria-label", "Close");
    head.appendChild(x);
    drawer.appendChild(head);
    drawer.appendChild(el("div", "q-strip"));
    var grid = el("div", "fgrid q-fields");
    FIELDS.forEach(function (f) {
      var lab = el("label", "", f[1]);
      var inp = el("input");
      inp.type = "number";
      inp.min = "0";
      inp.max = String(f[3]);
      inp.step = "1";
      inp.placeholder = "Unlimited";
      inp.setAttribute("data-q", f[0]);
      inp.addEventListener("input", function () { inp.removeAttribute("aria-invalid"); say(""); });
      inp.addEventListener("keydown", function (e) { if (e.key === "Enter") { e.preventDefault(); save(); } });
      edit.inputs[f[0]] = inp;
      lab.appendChild(inp);
      lab.appendChild(el("small", "", f[2] + "–" + f[3]));
      grid.appendChild(lab);
    });
    drawer.appendChild(grid);
    drawer.appendChild(el("p", "note q-hint"));
    var bar = el("div", "toolbar q-bar");
    edit.save = btn("pri", "Save", save, "save");
    edit.clear = btn("ghost", "Clear All", function () {
      FIELDS.forEach(function (f) { edit.inputs[f[0]].removeAttribute("aria-invalid"); });
      send("DELETE");
    }, "clear");
    bar.appendChild(edit.save);
    bar.appendChild(edit.clear);
    var msg = el("span", "q-msg");
    msg.setAttribute("role", "status");
    bar.appendChild(msg);
    drawer.appendChild(bar);
    drawer.addEventListener("keydown", function (e) { if (e.key === "Escape") close(); });
    fill(vm.quota);
    paintStrip();
    attach();
    poll();
  }
  function attach() {
    if (!drawer || !list) return;
    var vm = findVm(edit.off);
    if (!vm || locked(vm)) { close(); return; }
    hint(vm);
    var row = list.querySelector('[data-quota="' + edit.off + '"]');
    if (row && row.nextSibling !== drawer) list.insertBefore(drawer, row.nextSibling);
  }

  // The guest list is rebuilt on every poll. Give focus back to the
  // control that had it once the drawer is reattached.
  var focusKey = "";
  document.addEventListener("focusin", function (e) {
    focusKey = (drawer && drawer.contains(e.target) && e.target.getAttribute("data-q")) || "";
  });
  document.addEventListener("pointerdown", function (e) {
    if (!drawer || !drawer.contains(e.target)) focusKey = "";
  });

  function decorate(b) {
    if (!list) return;
    var g = (b && b.guests) || [];
    var rows = list.querySelectorAll(":scope > .row");
    if (rows.length !== g.length) return;
    g.forEach(function (vm, i) {
      var row = rows[i], off = offOf(vm);
      if (vm.act === "ISO" || off === "" || row.hasAttribute("data-quota")) return;
      row.setAttribute("data-quota", off);
      var st = row.querySelector(".st"), acts = row.querySelector(".acts");
      var text = pill(vm.quota);
      if (st && text) {
        var badge = el("span", "q-pill", text);
        badge.title = pillTitle(vm.quota);
        st.parentNode.appendChild(badge);
      }
      if (acts) {
        var b2 = btn("ghost", "Quotas", function () { open(findVm(off) || vm); });
        b2.disabled = locked(vm);
        if (b2.disabled) b2.title = WHY[vm.template ? "template" : "cloning"];
        acts.appendChild(b2);
      }
    });
    var k = focusKey;
    attach();
    if (k && drawer && document.activeElement === document.body) {
      var n = drawer.querySelector('[data-q="' + k + '"]');
      if (n) n.focus();
    }
  }

  var prev = R.onSpare;
  R.onSpare = function (b) {
    if (prev) prev(b);
    decorate(b);
    if (data && page() === "overview") paintCard();
    poll();
  };
  document.querySelectorAll("[data-go],[data-jump]").forEach(function (n) {
    n.addEventListener("click", function () {
      setTimeout(function () { if (data && page() === "overview") paintCard(); poll(true); }, 0);
    });
  });
  setInterval(poll, 4000);
  if (R.getSpare && R.getSpare()) { decorate(R.getSpare()); poll(); }
})();


// B16 guest snapshots.
(function () {
  var R = window.__raynu;
  var box = document.getElementById("spare-list");
  if (!R || !box) return;

  var ACTIVE = { pausing: "Pausing guest", disk: "Copying disk", state: "Saving device state", memory: "Copying memory" };
  var WHY = {
    name: "Use 1 to 12 letters, digits, dots, dashes, or underscores.",
    json: "The request was not understood.",
    nodisk: "This disk is no longer in the datastore.",
    nosnap: "That snapshot no longer exists.",
    template: "Templates cannot have snapshots.",
    cloning: "This disk is being cloned.",
    busy: "Another snapshot job is running.",
    clone_busy: "A disk clone is running. Try again when it finishes.",
    stopped: "The guest is stopped or stopping.",
    running: "Stop the guest first for a disk-only operation.",
    firmware: "The guest is still in firmware. Try again once the OS is up.",
    tsc: "This host cannot pause guests.",
    snapfull: "The host already holds 8 snapshots. Delete one first.",
    full: "Not enough free datastore space or disk slots.",
    mismatch: "The guest's memory, vCPUs, or devices differ from this snapshot. Stop the guest to revert the disk only.",
    corrupt: "The saved memory state failed its checksum. Nothing was changed.",
    version: "This snapshot was taken by another hypervisor version. Stop the guest to revert the disk only.",
    revert_irreversible: "The revert is already overwriting the disk and cannot be canceled.",
    pause_timeout: "The guest did not pause in time.",
    io: "A datastore I/O error stopped the job.",
    state: "The guest state could not be captured.",
    memory: "Guest memory could not be copied.",
    torn: "The revert stopped partway. The guest stays paused. Revert again or stop it.",
    catalog: "The snapshot catalog could not be read at boot.",
    unready: "The storage controller is not ready.",
    idle: "No snapshot job is running."
  };

  var guests = [];
  var snaps = [];
  var job = null;
  var openOff = 0;
  var openVm = null;
  var listBusy = false;
  var statBusy = false;
  var sending = false;
  var timer = 0;
  var seq = 0;
  var listKey = "";
  var focusEl = null;
  var wasLive = null;

  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text != null) n.textContent = text;
    return n;
  }
  function btn(text, cls, fn) {
    var b = el("button", cls, text);
    b.type = "button";
    b.addEventListener("click", function () { if (!b.disabled) fn(); });
    return b;
  }
  function allowed() {
    return !R.isUp() && R.getAuth() !== false;
  }
  function onGuests() {
    return !!document.querySelector('.pg.on[data-pg="guests"]');
  }
  function offOf(vm) {
    var m = String(vm.boot || "").match(/\/disk\/(\d+)\//);
    return m ? Number(m[1]) : 0;
  }
  function isOn(vm) { return !!(vm && (vm.stop || vm.paused)); }
  function active() { return !!(job && ACTIVE[job.state]); }
  function why(r, code) { return WHY[r] || ("Refused (" + (r || code) + ")"); }
  function size(bytes) {
    var mib = (bytes || 0) / 1048576;
    return mib >= 1024 ? (mib / 1024).toFixed(1) + " GiB" : Math.round(mib) + " MiB";
  }
  function when(unix) {
    return unix ? new Date(unix * 1000).toLocaleString() : "Time unknown";
  }

  function call(method, path, body) {
    return R.api(method, path, body ? JSON.stringify(body) : undefined).then(function (res) {
      return res.json().catch(function () { return {}; }).then(function (j) {
        return { ok: res.ok && j && j.ok !== false, status: res.status, j: j || {} };
      });
    });
  }

  // One drawer, moved under whichever row is open. The guest list is
  // rebuilt on every poll, so the drawer keeps its own state.
  var drawer = el("div", "snap-drawer");
  drawer.id = "snap-drawer";
  var head = el("div", "snap-head");
  var title = el("h3", "", "Snapshots");
  head.appendChild(title);
  var close = btn("×", "ghost snap-x", function () { toggle(0); });
  close.setAttribute("aria-label", "Close snapshots");
  head.appendChild(close);

  var form = el("form", "snap-form");
  var nameLab = el("label", "", "Name");
  var nameIn = el("input");
  nameIn.id = "snap-name";
  nameIn.maxLength = 12;
  nameIn.placeholder = "pre-patch";
  nameIn.autocomplete = "off";
  nameLab.appendChild(nameIn);
  var memLab = el("label", "snap-check");
  var memIn = el("input");
  memIn.type = "checkbox";
  memIn.id = "snap-mem";
  memLab.appendChild(memIn);
  memLab.appendChild(el("span", "", "Include live memory (pauses briefly)"));
  var take = el("button", "pri", "Take Snapshot");
  take.type = "submit";
  take.id = "snap-take";
  form.appendChild(nameLab);
  form.appendChild(memLab);
  form.appendChild(take);
  var hint = el("p", "note");
  hint.id = "snap-hint";

  var prog = el("div", "snap-prog");
  prog.id = "snap-prog";
  prog.hidden = true;
  var progLine = el("div", "snap-prog-line");
  var progText = el("span");
  var cancel = btn("Cancel", "ghost", function () {
    act("POST", "/perc/snapshot/cancel", null, function () { return ""; });
  });
  cancel.id = "snap-cancel";
  progLine.appendChild(progText);
  progLine.appendChild(cancel);
  var bar = el("div", "snap-bar");
  bar.setAttribute("role", "progressbar");
  bar.setAttribute("aria-valuemin", "0");
  bar.setAttribute("aria-valuemax", "100");
  var fill = el("div", "snap-fill");
  bar.appendChild(fill);
  prog.appendChild(progLine);
  prog.appendChild(bar);

  var msg = el("p", "snap-msg");
  msg.id = "snap-msg";
  msg.setAttribute("role", "status");
  var list = el("div", "snap-list");

  [head, form, hint, prog, msg, list].forEach(function (n) { drawer.appendChild(n); });

  drawer.addEventListener("focusin", function (e) { focusEl = e.target; });
  drawer.addEventListener("focusout", function (e) {
    var t = e.target;
    setTimeout(function () {
      if (focusEl === t && t.isConnected && document.activeElement !== t) focusEl = null;
    }, 0);
  });

  function say(text, bad) {
    msg.textContent = text || "";
    msg.className = bad ? "snap-msg bad" : "snap-msg";
  }

  function act(method, path, body, done) {
    if (!allowed() || sending) return;
    sending = true;
    seq++;
    say("");
    paint();
    call(method, path, body).then(function (r) {
      sending = false;
      seq++;
      if (r.ok) {
        say(done(r.j));
        return loadList(true).then(function () { R.loadSpare(); });
      }
      say(why(r.j.reason, r.status), true);
      paint();
      loadList(true);
    }).catch(function () {
      sending = false;
      say("The request did not reach the host.", true);
      paint();
    });
  }

  form.addEventListener("submit", function (e) {
    e.preventDefault();
    if (take.disabled) return;
    var name = nameIn.value.trim();
    if (!/^[A-Za-z0-9._-]{1,12}$/.test(name)) {
      say(WHY.name, true);
      nameIn.focus();
      return;
    }
    act("POST", "/perc/disks/" + openOff + "/snapshots", { name: name, memory: memIn.checked }, function () {
      nameIn.value = "";
      return "";
    });
  });

  function revert(s) {
    var live = s.has_memory && isOn(openVm);
    var q = "Revert guest " + openVm.id + " to \"" + s.name + "\"? ";
    if (live) q += "Disk and memory return to that moment. Everything since is lost.";
    else if (s.has_memory) q += "The guest is stopped, so only the disk is restored and the saved memory is not used. Everything on the disk since then is lost.";
    else q += "Everything on the disk since then is lost.";
    if (!window.confirm(q)) return;
    act("POST", "/perc/snapshots/" + s.id + "/revert", live ? {} : { disk_only: true }, function () {
      return "";
    });
  }
  function remove(s) {
    if (!window.confirm("Delete snapshot \"" + s.name + "\"? This cannot be undone.")) return;
    act("DELETE", "/perc/snapshots/" + s.id, null, function () { return "Deleted " + s.name + "."; });
  }

  function setJob(j) {
    var before = active();
    job = j || null;
    if (active() && !timer) timer = setInterval(loadStatus, 1000);
    if (!active() && timer) {
      clearInterval(timer);
      timer = 0;
    }
    if (before && job && !active()) {
      var what = job.op === "revert" ? (job.mode === "live" ? "Revert" : "Disk-only revert") : "Snapshot";
      var text = what + " " + job.state + ".";
      if (job.state === "done") text = job.op === "revert" ? what + " complete." : "Snapshot saved.";
      if (job.state === "failed") text = what + " failed: " + why(job.reason, "unknown");
      R.setS(text);
      if (job.off === openOff) say(text, job.state === "failed");
      return true;
    }
    return false;
  }

  function loadList(force) {
    if (!allowed() || !onGuests() || (listBusy && !force)) return Promise.resolve();
    listBusy = true;
    var mine = ++seq;
    return call("GET", "/perc/snapshots").then(function (r) {
      if (mine !== seq) return;
      listBusy = false;
      if (!r.ok) return;
      snaps = r.j.snapshots || [];
      var ended = setJob(r.j.job);
      paint();
      if (ended) R.loadSpare();
    }).catch(function () { if (mine === seq) listBusy = false; });
  }

  function loadStatus() {
    if (!active()) { setJob(job); return; }
    if (!allowed() || !onGuests() || statBusy || sending) return;
    statBusy = true;
    var mine = seq;
    call("GET", "/perc/snapshot/status").then(function (r) {
      statBusy = false;
      if (!r.ok || mine !== seq) return;
      if (setJob(r.j)) {
        loadList(true);
        R.loadSpare();
      }
      paint();
    }).catch(function () { statBusy = false; });
  }

  function paint() {
    if (!openVm) return;
    var on = isOn(openVm);
    var busy = active() || sending;
    title.textContent = "Snapshots · guest " + openVm.id;
    if (on !== wasLive) {
      memIn.checked = on;
      wasLive = on;
    }
    memIn.disabled = !on;
    if (!on) memIn.checked = false;
    take.disabled = busy || (on && !memIn.checked);
    if (!on) hint.textContent = "The guest is stopped. Start it to include live memory.";
    else if (!memIn.checked) hint.textContent = "Stop the guest to take a disk-only snapshot.";
    else hint.textContent = "The guest stays paused while its disk and memory are copied.";

    var mineJob = active() && job.off === openOff;
    prog.hidden = !mineJob;
    if (active() && !mineJob) hint.textContent = "A snapshot job is running on another guest.";
    if (mineJob) {
      var pct = job.total_bytes ? Math.min(100, Math.floor(job.copied_bytes * 100 / job.total_bytes)) : 0;
      var phase = ACTIVE[job.state];
      if (job.op === "revert" && job.state === "state") phase = "Checking saved state";
      progText.textContent = (job.op === "revert" ? (job.mode === "live" ? "Revert" : "Disk-only revert") : "Snapshot") + " · " + phase + " · " +
        size(job.copied_bytes) + " / " + size(job.total_bytes) + " (" + pct + "%)";
      fill.style.width = pct + "%";
      bar.setAttribute("aria-valuenow", String(pct));
      var locked = job.op === "revert" && (job.state === "disk" || job.state === "memory");
      cancel.disabled = sending || locked || job.cancelable === false;
      cancel.title = locked ? "A revert cannot be canceled once it overwrites the disk." : "";
    }

    var rows = snaps.filter(function (s) { return s.off === openOff; });
    var key = JSON.stringify([rows, on, busy, active() ? job.snap_id : 0]);
    if (key === listKey) return;
    listKey = key;
    list.textContent = "";
    if (!rows.length) {
      list.appendChild(el("p", "empty", "No snapshots for this guest."));
      return;
    }
    var table = el("table", "snap-table");
    var thead = el("thead");
    var hr = el("tr");
    ["Name", "Type", "Size", "Taken", ""].forEach(function (h) { hr.appendChild(el("th", "", h)); });
    thead.appendChild(hr);
    table.appendChild(thead);
    var tbody = el("tbody");
    rows.slice().reverse().forEach(function (s) {
      var tr = el("tr");
      tr.appendChild(el("td", "snap-n", s.name));
      var kind = el("td");
      kind.appendChild(el("span", s.has_memory ? "snap-badge mem" : "snap-badge", s.has_memory ? "Disk + RAM" : "Disk only"));
      tr.appendChild(kind);
      tr.appendChild(el("td", "", size((s.disk_mib + (s.mem_mib || 0)) * 1048576)));
      tr.appendChild(el("td", "", when(s.created_unix)));
      var acts = el("td", "snap-acts");
      var rv = btn(!on && s.has_memory ? "Revert disk" : "Revert", "ghost", function () { revert(s); });
      rv.disabled = busy || (on && !s.has_memory);
      if (on && !s.has_memory) rv.title = "Stop the guest to revert a disk-only snapshot.";
      else if (!on && s.has_memory) rv.title = "The guest is stopped. Only the disk is restored.";
      var del = btn("Delete", "danger", function () { remove(s); });
      del.disabled = sending || (active() && job.snap_id === s.id);
      acts.appendChild(rv);
      acts.appendChild(del);
      tr.appendChild(acts);
      tbody.appendChild(tr);
    });
    table.appendChild(tbody);
    list.appendChild(table);
  }
  memIn.addEventListener("change", paint);

  function toggle(off) {
    openOff = off === openOff ? 0 : off;
    openVm = null;
    wasLive = null;
    listKey = "";
    focusEl = null;
    nameIn.value = "";
    say("");
    if (drawer.parentNode) drawer.parentNode.removeChild(drawer);
    decorate();
    if (openOff) loadList(true);
  }

  function decorate() {
    var rows = box.querySelectorAll(":scope > .row");
    var keep = focusEl;
    var selA = 0, selB = 0;
    if (keep === nameIn) {
      selA = nameIn.selectionStart;
      selB = nameIn.selectionEnd;
    }
    var found = false;
    guests.forEach(function (vm, i) {
      var row = rows[i];
      if (!row) return;
      row.classList.add("snap-row");
      if (vm.act === "ISO") return;
      var acts = row.querySelector(".acts");
      var st = row.querySelector(".st");
      if (!acts) return;
      var off = offOf(vm);
      var b = acts.querySelector(".snap-btn");
      if (!b) {
        b = btn("Snapshots", "ghost snap-btn", function () { toggle(off); });
        acts.insertBefore(b, acts.querySelector("select"));
        if (vm.snaps > 0 && st) {
          st.parentNode.insertBefore(el("span", "snap-badge", vm.snaps + (vm.snaps === 1 ? " snap" : " snaps")), st.nextSibling);
        }
      }
      b.disabled = !off || !!vm.template || !!vm.cloning;
      if (!off) b.title = "Snapshots need a datastore disk.";
      var open = !!off && off === openOff && !b.disabled;
      b.classList.toggle("on", open);
      b.setAttribute("aria-expanded", open ? "true" : "false");
      if (open) {
        found = true;
        openVm = vm;
        if (row.nextSibling !== drawer) box.insertBefore(drawer, row.nextSibling);
      }
    });
    if (!found) {
      if (drawer.parentNode) drawer.parentNode.removeChild(drawer);
      if (openOff && guests.length) { openOff = 0; openVm = null; }
      return;
    }
    paint();
    if (keep && keep.isConnected && document.activeElement !== keep &&
        (!document.activeElement || document.activeElement === document.body)) {
      keep.focus({ preventScroll: true });
      if (keep === nameIn) nameIn.setSelectionRange(selA, selB);
    }
  }

  var prevSpare = R.onSpare;
  R.onSpare = function (b) {
    if (prevSpare) prevSpare(b);
    guests = (b && b.guests) || [];
    decorate();
  };
  if (R.getSpare && R.getSpare()) {
    guests = R.getSpare().guests || [];
    decorate();
  }
  setInterval(function () { if (!sending && (openOff || active())) loadList(false); }, 5000);
  document.addEventListener("click", function (e) {
    var t = e.target && e.target.closest ? e.target.closest('[data-go="guests"], [data-jump], #nav-vms button') : null;
    if (t) setTimeout(function () { loadList(false); }, 0);
  });
})();

if (!document.querySelector('script[src="/app2.js"]')) {
  var app2 = document.createElement("script");
  app2.src = "/app2.js";
  document.head.appendChild(app2);
}
