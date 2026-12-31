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
