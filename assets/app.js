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
})();
