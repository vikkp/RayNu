// Wave 14+ console modules (ADR-029). E7 RBAC.
(function () {
  var R = window.__raynu; if (!R) return;
  window.__raynu_app3 = true;

  var $ = function (id) { return document.getElementById(id); };
  var me = null;
  var badge = null;
  var card = null;
  var listEl = null;
  var formEl = null;
  var noteEl = null;
  var nameIn, passIn, roleIn;

  function roleOf() { return me && me.role ? me.role : ""; }
  function isAdmin() { return roleOf() === "admin"; }

  function paintBadge() {
    if (!badge) return;
    if (!me || !me.user) {
      badge.textContent = "";
      badge.hidden = true;
      return;
    }
    badge.hidden = false;
    badge.textContent = me.user + " (" + me.role + ")";
  }

  function say(text) { if (R.setS) R.setS(text); }

  function handle(res) {
    return res.json().catch(function () { return {}; }).then(function (j) {
      if (res.status === 403) {
        say("Forbidden (" + (j.role || "?") + " needs " + (j.required || "admin") + ")");
      } else if (!res.ok) {
        say("Refused (" + (j.reason || res.status) + ")");
      }
      return { res: res, j: j };
    });
  }

  function loadMe() {
    if (!R.api) return Promise.resolve();
    if (!R.getAuth || R.getAuth() !== true) {
      me = null;
      paintBadge();
      paintCard();
      if (listEl) listEl.textContent = "";
      return Promise.resolve();
    }
    return R.api("GET", "/auth/me").then(function (res) {
      return res.json().catch(function () { return {}; }).then(function (j) {
        if (res.status === 401) {
          me = null;
          paintBadge();
          paintCard();
          if (listEl) listEl.textContent = "";
          return;
        }
        if (res.status === 403) {
          say("Forbidden (" + (j.role || "?") + " needs " + (j.required || "admin") + ")");
        } else if (!res.ok) {
          say("Refused (" + (j.reason || res.status) + ")");
        }
        me = res.ok ? j : null;
        paintBadge();
        paintCard();
        if (!res.ok) return;
        if (isAdmin()) loadUsers();
        else if (listEl) listEl.textContent = "Users are visible to admins.";
      });
    }).catch(function () {});
  }

  function loadUsers() {
    if (!listEl) return;
    if (!R.getAuth || R.getAuth() === false) {
      listEl.textContent = "";
      return;
    }
    if (!isAdmin()) {
      listEl.textContent = "Users are visible to admins.";
      return;
    }
    R.api("GET", "/auth/users").then(handle).then(function (x) {
      if (!x.res.ok) {
        listEl.textContent = isAdmin() ? "" : "Users are visible to admins.";
        return;
      }
      var users = (x.j && x.j.users) || [];
      listEl.textContent = "";
      users.forEach(function (u) {
        var row = document.createElement("div");
        row.className = "toolbar";
        var label = document.createElement("span");
        label.textContent = u.name + " · " + u.role + (u.primary ? " · primary" : "");
        row.appendChild(label);
        if (isAdmin() && !u.primary) {
          var del = document.createElement("button");
          del.type = "button";
          del.className = "ghost";
          del.textContent = "Delete";
          del.onclick = function () {
            R.api("DELETE", "/auth/users/" + encodeURIComponent(u.name)).then(handle).then(function (y) {
              if (y.res.ok) { say("User deleted"); loadUsers(); }
            }).catch(function () { say("User delete dropped"); });
          };
          row.appendChild(del);
        }
        listEl.appendChild(row);
      });
    }).catch(function () { say("Users dropped"); });
  }

  function paintCard() {
    if (!card) return;
    var signed = R.getAuth && R.getAuth() === true;
    card.hidden = !signed;
    if (formEl) formEl.hidden = !isAdmin();
    if (noteEl) {
      noteEl.hidden = isAdmin();
      noteEl.textContent = signed && !isAdmin()
        ? "Signed in as " + roleOf() + ". User changes need an admin."
        : "";
    }
  }

  function mount() {
    var access = document.querySelector('[data-subpg="access"]');
    var opBox = $("op-box");
    if (!access || !opBox) return;
    badge = document.createElement("p");
    badge.className = "note";
    badge.id = "e7-role";
    badge.hidden = true;
    opBox.appendChild(badge);

    card = document.createElement("div");
    card.className = "panel";
    card.id = "e7-rbac";
    card.hidden = true;
    var h = document.createElement("h3");
    h.textContent = "Users & Roles (RBAC)";
    card.appendChild(h);
    noteEl = document.createElement("p");
    noteEl.className = "note";
    card.appendChild(noteEl);
    listEl = document.createElement("div");
    listEl.id = "e7-users";
    card.appendChild(listEl);

    formEl = document.createElement("div");
    var grid = document.createElement("div");
    grid.className = "fgrid";
    function field(label, props) {
      var lab = document.createElement("label");
      lab.appendChild(document.createTextNode(label));
      var input = document.createElement(props.tag || "input");
      Object.keys(props).forEach(function (k) {
        if (k !== "tag") input[k] = props[k];
      });
      lab.appendChild(input);
      grid.appendChild(lab);
      return input;
    }
    nameIn = field("Name", { maxLength: 16, autocomplete: "off" });
    passIn = field("Password", { type: "password", maxLength: 64, autocomplete: "new-password" });
    roleIn = field("Role", { tag: "select" });
    ["auditor", "operator", "admin"].forEach(function (r) {
      var o = document.createElement("option");
      o.value = r;
      o.textContent = r;
      roleIn.appendChild(o);
    });
    formEl.appendChild(grid);
    var bar = document.createElement("div");
    bar.className = "toolbar";
    var save = document.createElement("button");
    save.type = "button";
    save.className = "pri";
    save.textContent = "Save user";
    save.onclick = function () {
      var body = JSON.stringify({
        name: nameIn.value.trim(),
        password: passIn.value,
        role: roleIn.value
      });
      R.api("POST", "/auth/users", body).then(handle).then(function (x) {
        passIn.value = "";
        if (x.res.ok) { say("User saved"); nameIn.value = ""; loadUsers(); }
      }).catch(function () { passIn.value = ""; say("User save dropped"); });
    };
    bar.appendChild(save);
    formEl.appendChild(bar);
    card.appendChild(formEl);

    var sec = $("e10-sec");
    if (sec && sec.parentNode === opBox) opBox.appendChild(card);
    else access.appendChild(card);
  }

  mount();
  var lastKey = (R.getAuth && R.getAuth() === true && R.auth) ? R.auth() : "";
  var prevAuth = R.onAuth;
  R.onAuth = function (ok) {
    if (prevAuth) prevAuth(ok);
    var key = ok === true ? (R.auth ? R.auth() : "1") : "";
    if (key !== lastKey) {
      lastKey = key;
      loadMe();
    }
  };
  if (R.getAuth && R.getAuth() === true) loadMe();
})();
