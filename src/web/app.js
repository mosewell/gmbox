/* Reader logic: list, search, open, read-state, keyboard shortcuts. */
(function () {
  "use strict";

  var state = {
    meta: null,
    folder: "inbox",
    query: "",
    threads: [],
    total: 0,
    offset: 0,
    limit: 40,
    cursor: -1,
    open: null,       // { id, index }
    threadMessages: [],
    labels: [],
    labelSort: "count",
    sort: { by: "date", dir: "desc" },
    layout: "vertical",   // "vertical" = list above message, "horizontal" = list left of it
  };

  var $ = function (id) { return document.getElementById(id); };
  var rowsEl = $("rows");

  var NAV = [
    { key: "inbox", label: "Inbox", icon: "inbox" },
    { key: "starred", label: "Starred", icon: "star" },
    { key: " snoozed", label: "Snoozed", icon: "clock", hidden: true },
    { key: "sent", label: "Sent", icon: "send" },
    { key: "drafts", label: "Drafts", icon: "draft" },
    { key: "all", label: "All Mail", icon: "archive" },
    { key: "spam", label: "Spam", icon: "spam" },
    { key: "trash", label: "Trash", icon: "trash" }
  ];

  var ICONS = {
    inbox: "M19 3H5c-1.1 0-2 .9-2 2v14c0 1.1.9 2 2 2h14c1.1 0 2-.9 2-2V5c0-1.1-.9-2-2-2zm0 12h-4c0 1.66-1.35 3-3 3s-3-1.34-3-3H5V5h14v10z",
    star: "M12 17.27 18.18 21l-1.64-7.03L22 9.24l-7.19-.61L12 2 9.19 8.63 2 9.24l5.46 4.73L5.82 21z",
    send: "M2.01 21 23 12 2.01 3 2 10l15 2-15 2z",
    draft: "M3 17.25V21h3.75L17.81 9.94l-3.75-3.75L3 17.25zM20.71 7.04c.39-.39.39-1.02 0-1.41l-2.34-2.34a1 1 0 0 0-1.41 0l-1.83 1.83 3.75 3.75 1.83-1.83z",
    archive: "M20.54 5.23l-1.39-1.68C18.88 3.21 18.47 3 18 3H6c-.47 0-.88.21-1.16.55L3.46 5.23C3.17 5.57 3 6.02 3 6.5V19c0 1.1.9 2 2 2h14c1.1 0 2-.9 2-2V6.5c0-.48-.17-.93-.46-1.27zM12 17.5 6.5 12H10v-2h4v2h3.5L12 17.5z",
    spam: "M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm1 15h-2v-2h2v2zm0-4h-2V7h2v6z",
    trash: "M6 19c0 1.1.9 2 2 2h8c1.1 0 2-.9 2-2V7H6v12zM19 4h-3.5l-1-1h-5l-1 1H5v2h14V4z",
    attach: "M16.5 6v11.5c0 2.21-1.79 4-4 4s-4-1.79-4-4V5a2.5 2.5 0 0 1 5 0v10.5c0 .55-.45 1-1 1s-1-.45-1-1V6H10v9.5a2.5 2.5 0 0 0 5 0V5.5a4 4 0 0 0-8 0v10.5c0 3.04 2.46 5.5 5.5 5.5s5.5-2.46 5.5-5.5V6h-1.5z",
    clock: "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zm1 10.59V7h-2v6.41l4.59 4.59 1.41-1.41L13 12.59z",
    download: "M19 9h-4V3H9v6H5l7 7 7-7zM5 18v2h14v-2H5z",
    close: "M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"
  };

  var AVATAR_COLORS = ["#1a73e8", "#e37400", "#0f9d58", "#d93025", "#ab47bc", "#00897b",
                       "#f06292", "#5c6bc0", "#7cb342", "#6d4c41", "#0b8043", "#c2185b"];

  function svgIcon(name, size) {
    size = size || 20;
    return '<svg viewBox="0 0 24 24" width="' + size + '" height="' + size + '"><path fill="currentColor" d="' +
      (ICONS[name] || "") + '"/></svg>';
  }

  function esc(s) {
    return String(s == null ? "" : s)
      .replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;").replace(/'/g, "&#39;");
  }

  function highlight(text, query) {
    var safe = esc(text);
    if (!query) return safe;
    var terms = query.split(/\s+/).filter(function (t) {
      return t.length > 1 && t.indexOf(":") !== 0;
    }).map(function (t) { return t.replace(/^[-+]/, "").replace(/[^\w]/g, ""); }).filter(Boolean);
    if (!terms.length) return safe;
    var re = new RegExp("(" + terms.map(function (t) { return t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"); }).join("|") + ")", "ig");
    return safe.replace(re, "<mark>$1</mark>");
  }

  function initials(name, email) {
    var s = (name || email || "?").trim();
    if (!s) return "?";
    var parts = s.split(/\s+/);
    if (parts.length >= 2) return (parts[0][0] + parts[1][0]).toUpperCase();
    return s.slice(0, 1).toUpperCase();
  }

  function avatarColor(name, email) {
    var s = (email || name || "?");
    var h = 0;
    for (var i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) >>> 0;
    return AVATAR_COLORS[h % AVATAR_COLORS.length];
  }

  function avatar(name, email, cls) {
    return '<div class="avatar ' + (cls || "") + '" style="background:' + avatarColor(name, email) + '">' +
      esc(initials(name, email)) + "</div>";
  }

  function fmtDate(ts) {
    if (!ts) return "";
    var d = new Date(ts * 1000);
    var now = new Date();
    var sameYear = d.getFullYear() === now.getFullYear();
    if (sameYear && d.getMonth() === now.getMonth() && d.getDate() === now.getDate()) {
      return d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
    }
    var months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if (sameYear) return months[d.getMonth()] + " " + d.getDate();
    return (d.getMonth() + 1) + "/" + d.getDate() + "/" + String(d.getFullYear()).slice(2);
  }

  function fmtFull(ts) {
    if (!ts) return "";
    var d = new Date(ts * 1000);
    return d.toLocaleString([], { weekday: "short", year: "numeric", month: "short", day: "numeric",
      hour: "numeric", minute: "2-digit" });
  }

  function fmtSize(n) {
    n = Number(n) || 0;
    if (n < 1024) return n + " B";
    if (n < 1024 * 1024) return (n / 1024).toFixed(1) + " KB";
    return (n / 1024 / 1024).toFixed(1) + " MB";
  }

  function api(path, opts) {
    return fetch(path, opts).then(function (r) {
      if (!r.ok) throw new Error("HTTP " + r.status);
      if (r.status === 204) return {};
      return r.json();
    });
  }


  /* ---------- split view: list + reading pane, stacked or side by side ---------- */
  var SPLIT_MIN_V = 120;      // minimum height of the list pane
  var SPLIT_MIN_READ_V = 160; // space left for the reading pane
  var SPLIT_MIN_H = 280;      // minimum width of the list pane
  var H_KEY = "gmbox.layout";
  var HV_KEY = "gmbox.splitHeight";
  var HW_KEY = "gmbox.splitWidth";

  function horizontal() { return state.layout === "horizontal"; }

  function listSize(fallback, min, avail, key) {
    var v = parseInt(localStorage.getItem(key), 10);
    var def = Math.round(avail * fallback);
    if (isNaN(v) || v < min) return def;
    return Math.min(v, Math.max(min, avail));
  }

  function splitHeight() {
    var content = $("content");
    var avail = Math.max(SPLIT_MIN_V, content.clientHeight - SPLIT_MIN_READ_V - 9);
    return listSize(0.45, SPLIT_MIN_V, avail, HV_KEY);
  }

  function splitWidth() {
    var content = $("content");
    var avail = Math.max(SPLIT_MIN_H, Math.floor(content.clientWidth * 0.72));
    return listSize(0.42, SPLIT_MIN_H, avail, HW_KEY);
  }

  function applySplit(openMessage) {
    var content = $("content");
    var list = $("listpane");
    var read = $("readpane");
    var bar = $("splitter");
    content.classList.toggle("hsplit", horizontal());
    bar.setAttribute("aria-orientation", horizontal() ? "vertical" : "horizontal");
    if (openMessage) {
      list.style.flex = horizontal()
        ? "0 0 " + splitWidth() + "px"
        : "0 0 " + splitHeight() + "px";
      list.hidden = false;
      read.hidden = false;
      bar.hidden = false;
    } else {
      list.style.flex = "";
      list.hidden = false;
      read.hidden = true;
      bar.hidden = true;
    }
  }

  function setLayout(name) {
    if (name !== "horizontal") name = "vertical";
    state.layout = name;
    try { localStorage.setItem(H_KEY, name); } catch (e) { /* ignore */ }
    applySplit(!!state.open);
    renderUserMenu();
  }

  function loadLayout() {
    var v = null;
    try { v = localStorage.getItem(H_KEY); } catch (e) { /* ignore */ }
    state.layout = v === "horizontal" ? "horizontal" : "vertical";
  }

  /* ---------- account / layout menu ---------- */
  function renderUserMenu() {
    var items = $("user-menu").querySelectorAll(".um-item");
    Array.prototype.forEach.call(items, function (b) {
      var on = b.getAttribute("data-layout") === state.layout;
      b.classList.toggle("on", on);
      b.setAttribute("aria-checked", on ? "true" : "false");
    });
  }

  function toggleUserMenu(open) {
    var menu = $("user-menu");
    var btn = $("me-avatar");
    var show = open === undefined ? menu.hidden : open;
    menu.hidden = !show;
    btn.setAttribute("aria-expanded", show ? "true" : "false");
    if (show) renderUserMenu();
  }

  function initUserMenu() {
    $("me-avatar").addEventListener("click", function (ev) {
      ev.stopPropagation();
      toggleUserMenu();
    });
    Array.prototype.forEach.call($("user-menu").querySelectorAll(".um-item"), function (b) {
      b.addEventListener("click", function () {
        setLayout(b.getAttribute("data-layout"));
        toggleUserMenu(false);
      });
    });
    document.addEventListener("click", function (ev) {
      if ($("user-menu").hidden) return;
      if (!ev.target.closest || !ev.target.closest("#user-menu") && ev.target.id !== "me-avatar") {
        toggleUserMenu(false);
      }
    });
  }

  function initSplitter() {
    var bar = $("splitter");
    var content = $("content");
    bar.addEventListener("dblclick", function () {
      localStorage.removeItem(horizontal() ? HW_KEY : HV_KEY);
      applySplit(true);
    });
    bar.addEventListener("mousedown", function (ev) {
      ev.preventDefault();
      var rect = content.getBoundingClientRect();
      bar.classList.add("active");
      document.body.classList.add("resizing");
      if (horizontal()) document.body.classList.add("hsplit-resize");

      var horiz = horizontal();
      function move(e) {
        var el = $("listpane");
        if (horiz) {
          var w = e.clientX - rect.left - 4;
          var maxW = Math.max(SPLIT_MIN_H, Math.floor(content.clientWidth * 0.72));
          if (w < SPLIT_MIN_H) w = SPLIT_MIN_H;
          if (w > maxW) w = maxW;
          el.style.flex = "0 0 " + w + "px";
        } else {
          var h = e.clientY - rect.top - 4;
          var maxH = Math.max(SPLIT_MIN_V, Math.floor(content.clientHeight) - SPLIT_MIN_READ_V - 9);
          if (h < SPLIT_MIN_V) h = SPLIT_MIN_V;
          if (h > maxH) h = maxH;
          el.style.flex = "0 0 " + h + "px";
        }
      }
      function up() {
        document.removeEventListener("mousemove", move);
        document.removeEventListener("mouseup", up);
        bar.classList.remove("active");
        document.body.classList.remove("resizing", "hsplit-resize");
        var style = $("listpane").style.flex || "";
        var m = /([0-9]+)px/.exec(style);
        if (m) localStorage.setItem(horiz ? HW_KEY : HV_KEY, m[1]);
      }
      document.addEventListener("mousemove", move);
      document.addEventListener("mouseup", up);
    });
    window.addEventListener("resize", function () { if (state.open) applySplit(true); });
  }


  /* ---------- labels from the mbox ---------- */
  var LABEL_ICON = "M5.5 3h7.6c.53 0 1.04.21 1.41.59l6.4 6.4c.78.78.78 2.04 0 2.82l-7.6 7.6c-.78.78-2.04.78-2.82 0l-6.4-6.4A2 2 0 0 1 3.5 12.6V5a2 2 0 0 1 2-2zm2.25 4.2a1.75 1.75 0 1 0 0 3.5 1.75 1.75 0 0 0 0-3.5z";

  function loadLabels() {
    return api("/api/labels?sort=" + state.labelSort).then(function (data) {
      state.labels = data.labels || [];
      renderLabels();
    }).catch(function () {});
  }

  function renderLabels() {
    var group = $("nav-labels-group");
    var box = $("nav-labels");
    if (!state.labels.length) { group.hidden = true; return; }
    group.hidden = false;
    $("nav-labels-sort").innerHTML = state.labelSort === "count" ? "A&ndash;Z" : "By size";
    var active = currentLabel();
    box.innerHTML = state.labels.map(function (l) {
      var name = prettyLabel(l.label);
      return '<div class="nav-item' + (active === l.label ? " active" : "") + '" data-label="' + esc(l.label) + '" title="' + esc(name) + '">' +
        '<svg viewBox="0 0 24 24" width="20" height="20"><path fill="currentColor" d="' + LABEL_ICON + '"/></svg>' +
        '<span class="label">' + esc(name) + "</span>" +
        '<span class="count">' + l.count + "</span></div>";
    }).join("");
    Array.prototype.forEach.call(box.querySelectorAll(".nav-item"), function (el) {
      el.addEventListener("click", function () {
        var name = el.getAttribute("data-label");
        var q = 'label:"' + name + '"';
        state.query = state.query === q ? "" : q;
        $("search").value = state.query;
        $("search-clear").hidden = !state.query;
        state.cursor = -1;
        closeMessage();
        loadList(true);
      });
    });
  }

  function currentLabel() {
    var m = /^label:"([^"]+)"$/.exec(state.query);
    return m ? m[1] : "";
  }

  function prettyLabel(l) {
    if (l.indexOf("category ") === 0) return l.slice(9).replace(/\b\w/g, function (c) { return c.toUpperCase(); });
    return l.replace(/\b\w/g, function (c) { return c.toUpperCase(); });
  }

  /* ---------- sidebar ---------- */
  function renderNav() {
    var counts = (state.meta && state.meta.counts) || {};
    var html = "";
    NAV.forEach(function (item) {
      if (item.hidden) return;
      var n = item.key === "all" ? (state.meta ? state.meta.total : 0) : (counts[item.key] || 0);
      var active = state.folder === item.key && !state.query;
      html += '<div class="nav-item' + (active ? " active" : "") + '" data-folder="' + item.key + '" title="' + esc(item.label) + '">' +
        svgIcon(item.icon) + '<span class="label">' + esc(item.label) + "</span>" +
        (n > 0 ? '<span class="count">' + n + "</span>" : "") + "</div>";
    });
    $("nav-list").innerHTML = html;
    Array.prototype.forEach.call($("nav-list").querySelectorAll(".nav-item"), function (el) {
      el.addEventListener("click", function () {
        state.folder = el.getAttribute("data-folder");
        state.query = "";
        var box = document.getElementById("search");
        if (box) box.value = "";
        var clr = document.getElementById("search-clear");
        if (clr) clr.hidden = true;
        state.cursor = -1;
        closeMessage();
        loadList(true);
      });
    });
    var foot = state.meta
      ? esc(state.meta.name) + " &middot; " + state.meta.total + " messages<br>" +
        esc(state.meta.mbox || "") + "<br>indexed " + esc(indexedWhen())
      : "";
    $("nav-foot").innerHTML = foot;
  }

  function indexedWhen() {
    if (!state.meta || !state.meta.indexed_at) return "";
    var d = new Date(Number(state.meta.indexed_at) * 1000);
    return isNaN(d) ? "" : d.toLocaleString();
  }


  /* ---------- sortable columns ---------- */
  var ATT_ICON = 18;   // attachment glyph size, used everywhere
  var SORTS = ["date", "sender", "subject", "attachments"];
  var SORT_KEY = "gmbox.sort";

  function loadSort() {
    try {
      var raw = localStorage.getItem(SORT_KEY);
      if (raw) {
        var v = JSON.parse(raw);
        if (v && SORTS.indexOf(v.by) >= 0 && (v.dir === "asc" || v.dir === "desc")) {
          state.sort = { by: v.by, dir: v.dir };
        }
      }
    } catch (e) { /* ignore */ }
  }

  function saveSort() {
    try { localStorage.setItem(SORT_KEY, JSON.stringify(state.sort)); } catch (e) { /* ignore */ }
  }

  function renderListHead() {
    var btns = $("listhead").querySelectorAll(".lh");
    Array.prototype.forEach.call(btns, function (b) {
      var on = b.getAttribute("data-sort") === state.sort.by;
      b.classList.toggle("on", on);
      b.setAttribute("aria-sort", on ? (state.sort.dir === "asc" ? "ascending" : "descending") : "none");
      var arrow = b.querySelector(".arrow");
      if (!arrow) {
        arrow = document.createElement("span");
        arrow.className = "arrow";
        b.appendChild(arrow);
      }
      arrow.textContent = on ? (state.sort.dir === "asc" ? "\u25B2" : "\u25BC") : "";
      b.title = on
        ? "Sorted by " + b.textContent.trim() + " (" + (state.sort.dir === "asc" ? "ascending" : "descending") + ") — click to reverse"
        : "Sort by " + b.textContent.trim();
    });
  }

  function setSort(by) {
    if (state.sort.by === by) {
      state.sort.dir = state.sort.dir === "asc" ? "desc" : "asc";
    } else {
      // sensible first direction per column
      state.sort.by = by;
      state.sort.dir = (by === "date" || by === "attachments") ? "desc" : "asc";
    }
    saveSort();
    renderListHead();
    loadList(true);
  }

  function initSortHeaders() {
    var clip = $("listhead").querySelector(".clip-ico");
    if (clip) clip.innerHTML = svgIcon("attach", ATT_ICON);
    Array.prototype.forEach.call($("listhead").querySelectorAll(".lh"), function (b) {
      b.addEventListener("click", function () { setSort(b.getAttribute("data-sort")); });
    });
    renderListHead();
  }

  /* ---------- list ---------- */
  function loadList(reset) {
    if (reset) { state.offset = 0; state.threads = []; }
    var url = "/api/list?folder=" + encodeURIComponent(state.folder) +
      "&q=" + encodeURIComponent(state.query) +
      "&offset=" + state.offset + "&limit=" + state.limit +
      "&sort=" + encodeURIComponent(state.sort.by) + "&dir=" + state.sort.dir;
    showLoading(true);
    api(url).then(function (data) {
      showLoading(false);
      state.total = data.total || 0;
      if (reset) {
        state.threads = data.threads || [];
        state.offset = state.threads.length;
      } else {
        state.threads = state.threads.concat(data.threads || []);
        state.offset = state.threads.length;
      }
      renderRows();
      renderNav();
    }).catch(function (e) {
      showLoading(false);
      rowsEl.innerHTML = '<div class="empty"><h2>Could not load messages</h2><div>' + esc(String(e)) + "</div></div>";
    });
  }

  function renderRows() {
    if (!state.threads.length) {
      rowsEl.innerHTML = '<div class="empty"><h2>' +
        (state.query ? "No results found" : "No messages") + "</h2><div>" +
        (state.query ? "Try different keywords, or use search operators such as from:, to:, cc:, subject:, label:, has:attachment, is:unread, newer:2024-01-01, filename:, larger:10M, or {term1 term2} for OR." : "This folder is empty.") +
        "</div></div>";
      $("list-status").textContent = "";
      return;
    }
    var html = "";
    state.threads.forEach(function (t, i) {
      var starred = !!t.starred;
      var unread = (t.unread || 0) > 0;
      var sender = t.from_name || t.from_email || "(no sender)";
      html += '<div class="row' + (unread ? " unread" : "") + (state.cursor === i ? " selected" : "") + '" data-i="' + i + '">' +
        '<span class="star' + (starred ? " on" : "") + '">' + svgIcon("star", 18) + "</span>" +
        '<span class="sender">' + highlight(sender, state.query) + "</span>" +
        '<span class="subj"><span class="subject-text">' + highlight(t.subject || "(no subject)", state.query) + "</span>" +
        (t.snippet ? ' <span class="snippet">&ndash; ' + highlight(t.snippet, state.query) + "</span>" : "") + "</span>" +
        '<span class="badges">' +
          (t.count > 1 ? '<span class="badge-count">(' + t.count + ")</span>" : "") +
          (t.attachments > 0 ? '<span class="badge-att">' + svgIcon("attach", ATT_ICON) + "</span>" : "") +
        "</span>" +
        '<span class="date">' + esc(fmtDate(t.date)) + "</span>" +
        "</div>";
    });
    rowsEl.innerHTML = html;
    Array.prototype.forEach.call(rowsEl.querySelectorAll(".row"), function (el) {
      el.addEventListener("click", function () { openThread(Number(el.getAttribute("data-i"))); });
    });
    $("list-status").textContent = state.threads.length < state.total
      ? "Showing " + state.threads.length + " of " + state.total : "";
    if (state.threads.length < state.total) {
      var btn = document.createElement("button");
      btn.className = "loadmore";
      btn.textContent = "Load more";
      btn.addEventListener("click", function () { loadList(false); });
      $("list-status").appendChild(document.createTextNode(" "));
      $("list-status").appendChild(btn);
    }
  }

  function moveCursor(delta) {
    if (state.open) return;
    if (!state.threads.length) return;
    state.cursor = Math.max(0, Math.min(state.threads.length - 1, state.cursor + delta));
    var el = rowsEl.querySelector('.row[data-i="' + state.cursor + '"]');
    if (el) el.scrollIntoView({ block: "nearest" });
    renderRows();
  }

  /* ---------- reading ---------- */
  function openThread(i) {
    var t = state.threads[i];
    if (!t) return;
    state.cursor = i;
    renderRows();
    showLoading(true);
    api("/api/thread/" + encodeURIComponent(t.id)).then(function (data) {
      state.threadMessages = data.messages || [];
      state.open = { id: t.id, index: i };
      // The list row summarises the newest message (sender, subject, snippet
      // and date all come from it), so open the conversation on that message.
      renderThread(state.threadMessages.length - 1);
      markRead(state.threadMessages.map(function (m) { return m.id; }));
      applySplit(true);
      showLoading(false);
    }).catch(function () { showLoading(false); });
  }

  function markRead(ids) {
    if (!ids.length) return;
    fetch("/api/read", { method: "POST", body: JSON.stringify({ ids: ids }) }).catch(function () {});
  }

  function renderThread(k) {
    var msgs = state.threadMessages;
    if (!msgs.length) return;
    k = Math.max(0, Math.min(msgs.length - 1, k));
    var m = msgs[k];
    state.open.k = k;
    $("read-position").textContent = msgs.length > 1 ? (k + 1) + " of " + msgs.length : "";
    $("msg-subject").textContent = m.subject || "(no subject)";
    $("msg-meta").innerHTML =
      avatar(m.from_name, m.from_email, "sm") +
      '<div class="who"><div class="name">' + esc(m.from_name || m.from_email) +
      ' <span class="addr">&lt;' + esc(m.from_email) + "&gt;</span>" +
      '<div class="to">to ' + esc(m.to || "me") + "</div></div>" +
      '<div class="when" title="' + esc(fmtFull(m.date_ts)) + '">' + esc(fmtFull(m.date_ts)) + "</div>";

    var bodyEl = $("msg-body");
    bodyEl.innerHTML = '<div class="spinner" style="margin:24px auto"></div>';
    api("/api/message/" + m.id + "/body?format=html").then(function (data) {
      if (data.kind === "html") {
        var frame = document.createElement("iframe");
        // No allow-scripts: mail scripts cannot run.  allow-same-origin only lets us
        // measure the frame so it grows to fit the message.
        frame.setAttribute("sandbox", "allow-same-origin allow-popups allow-popups-to-escape-sandbox");
        frame.setAttribute("loading", "lazy");
        bodyEl.innerHTML = "";
        bodyEl.appendChild(frame);
        autoSize(frame, data.body);
      } else {
        var pre = document.createElement("pre");
        pre.className = "plain";
        pre.textContent = data.body || "(empty message)";
        bodyEl.innerHTML = "";
        bodyEl.appendChild(pre);
      }
    }).catch(function (e) {
      bodyEl.innerHTML = '<div class="empty">Could not load this message.<br>' + esc(String(e)) + "</div>";
    });

    var attEl = $("msg-attachments");
    var atts = [];
    msgs.forEach(function (x) { (x.attachments || []).forEach(function (a, i) { atts.push({ a: a, mid: x.id, i: i }); }); });
    if (!atts.length) {
      attEl.hidden = true;
      attEl.innerHTML = "";
    } else {
      attEl.hidden = false;
      var h = '<div class="att-head">' + atts.length + " " + (atts.length === 1 ? "attachment" : "attachments") + "</div><div class=\"att-grid\">";
      atts.forEach(function (x, n) {
        h += '<a class="att-chip" href="/api/message/' + x.mid + "/attachment/" + x.i +
          '" data-att="' + n + '" title="' + esc(x.a.name) + ' (' + esc(x.a.mime || "") + ')">' +
          '<span class="ico">' + svgIcon("attach", ATT_ICON) + "</span><span><span class=\"nm\">" + esc(x.a.name) +
          '</span><br><span class="sz">' + esc(fmtSize(x.a.size)) + "</span></span>" +
          '<span class="dl" data-dl="' + n + '" title="Download" aria-label="Download ' + esc(x.a.name) + '">' +
          svgIcon("download", 18) + "</span></a>";
      });
      attEl.innerHTML = h + "</div>";
      attState.atts = atts;
    }
    $("read-scroll").scrollTop = 0;
  }

  function autoSize(frame, html) {
    frame.srcdoc =
      '<!DOCTYPE html><html><head><meta charset="utf-8">' +
      "<base target=\"_blank\">" +
      "<style>html,body{margin:0;padding:0;overflow:hidden;background:#fff;}" +
      "body{font-family:Roboto,Arial,Helvetica,sans-serif;font-size:14px;color:#202124;}" +
      "img{max-width:100%;height:auto}</style></head><body>" + html + "</body></html>";
    frame.addEventListener("load", function () {
      try {
        var h = frame.contentDocument.documentElement.scrollHeight;
        if (h > 0) frame.style.height = (h + 24) + "px";
      } catch (e) { /* sandboxed: keep default height */ }
    });
  }


  // ------------------------------------------------- attachment preview/download
  var attState = { atts: [], current: -1 };

  function attUrl(x) {
    return "/api/message/" + x.mid + "/attachment/" + x.i;
  }

  function previewable(mime, name) {
    mime = (mime || "").toLowerCase();
    var n = (name || "").toLowerCase();
    if (mime.indexOf("image/") === 0) return "image";
    if (mime === "application/pdf" || n.slice(-4) === ".pdf") return "pdf";
    if (mime.indexOf("text/") === 0 ||
        /\.(txt|csv|json|xml|log|md|ics|yaml|yml)$/i.test(n) ||
        mime === "application/json") return "text";
    return null;
  }

  function closeAttachment() {
    var v = $("att-viewer");
    v.hidden = true;
    $("att-stage").innerHTML = "";
    attState.current = -1;
  }

  function openAttachment(n, forceDownload) {
    var x = attState.atts[n];
    if (!x) return;
    attState.current = n;
    var url = attUrl(x);
    var kind = forceDownload ? null : previewable(x.a.mime, x.a.name);
    $("att-name").textContent = x.a.name;
    $("att-size").textContent = fmtSize(x.a.size) + (x.a.mime ? "  ·  " + x.a.mime : "");

    if (!kind) {
      downloadAttachment(x);
      return;
    }
    var stage = $("att-stage");
    if (kind === "image") {
      stage.innerHTML = '<img alt="' + esc(x.a.name) + '" src="' + url + '">';
    } else if (kind === "pdf") {
      stage.innerHTML = '<iframe src="' + url + '" title="' + esc(x.a.name) + '"></iframe>';
    } else {
      stage.innerHTML = '<pre>Loading…</pre>';
      fetch(url).then(function (r) { return r.text(); }).then(function (t) {
        var pre = stage.querySelector("pre");
        if (pre) pre.textContent = t.length > 400000 ? t.slice(0, 400000) + "\n\n[truncated]" : t;
      }).catch(function (e) {
        stage.innerHTML = '<div class="note">Could not load ' + esc(x.a.name) + "<br>" + esc(String(e)) + "</div>";
      });
    }
    $("att-viewer").hidden = false;
  }

  function downloadAttachment(x) {
    var url = attUrl(x);
    showLoading(true);
    fetch(url).then(function (r) {
      if (!r.ok) throw new Error("HTTP " + r.status);
      return r.blob();
    }).then(function (blob) {
      showLoading(false);
      var a = document.createElement("a");
      var href = URL.createObjectURL(blob);
      a.href = href;
      a.download = x.a.name || "attachment";
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      setTimeout(function () { URL.revokeObjectURL(href); }, 20000);
    }).catch(function (e) {
      showLoading(false);
      // last resort: let the browser handle the URL itself
      window.location = url;
      window.alert("Could not download " + (x.a.name || "the attachment") + ": " + e);
    });
  }

  function initAttachmentViewer() {
    $("msg-attachments").addEventListener("click", function (ev) {
      var dl = ev.target.closest ? ev.target.closest("[data-dl]") : null;
      var chip = ev.target.closest ? ev.target.closest("[data-att]") : null;
      if (!chip) return;
      ev.preventDefault();
      if (dl) {
        downloadAttachment(attState.atts[parseInt(dl.getAttribute("data-dl"), 10)]);
      } else {
        openAttachment(parseInt(chip.getAttribute("data-att"), 10), false);
      }
    });
    $("att-close").innerHTML = svgIcon("close", 20);
    $("att-download").innerHTML = svgIcon("download", 20);
    $("att-close").addEventListener("click", closeAttachment);
    $("att-download").addEventListener("click", function () {
      if (attState.current >= 0) downloadAttachment(attState.atts[attState.current]);
    });
    $("att-viewer").addEventListener("click", function (ev) {
      if (ev.target === $("att-viewer") || ev.target === $("att-stage")) closeAttachment();
    });
  }

  function closeMessage() {
    state.open = null;
    applySplit(false);
  }

  function showLoading(on) {
    $("loading").className = "loading" + (on ? " on" : "");
  }

  /* ---------- search ---------- */
  var searchTimer = null;
  function onSearchInput() {
    var v = $("search").value;
    $("search-clear").hidden = !v;
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(function () {
      state.query = v.trim();
      state.cursor = -1;
      closeMessage();
      loadList(true);
    }, 250);
  }

  /* ---------- boot ---------- */
  function boot() {
    api("/api/state").then(function (meta) {
      state.meta = meta;
      var av = $("me-avatar");
      var owner = meta.owner || "";
      av.textContent = owner ? owner.slice(0, 1).toUpperCase() : "A";
      av.style.background = avatarColor(owner, owner);
      av.title = owner || "";
      renderNav();
      loadLabels();
      loadList(true);
    }).catch(function (e) {
      $("rows").innerHTML = '<div class="empty"><h2>Cannot reach the index</h2><div>' + esc(String(e)) + "</div></div>";
    });

    $("search").addEventListener("input", onSearchInput);
    $("search").addEventListener("keydown", function (ev) {
      if (ev.key === "Escape") { $("search").value = ""; onSearchInput(); $("search").blur(); }
      if (ev.key === "Enter") { $("search").blur(); }
    });
    $("search-clear").addEventListener("click", function () {
      $("search").value = ""; onSearchInput(); $("search").focus();
    });
    loadLayout();
    initSplitter();
    initUserMenu();
    applySplit(false);
    initAttachmentViewer();
    loadSort();
    initSortHeaders();
    $("nav-labels-sort").addEventListener("click", function () {
      state.labelSort = state.labelSort === "count" ? "name" : "count";
      loadLabels();
    });
    $("back-btn").addEventListener("click", function () { closeMessage(); renderRows(); });
    $("refresh-btn").addEventListener("click", function () { closeMessage(); loadLabels(); loadList(true); });
    $("logo-home").addEventListener("click", function (ev) {
      ev.preventDefault();
      state.folder = "inbox"; state.query = ""; $("search").value = ""; $("search-clear").hidden = true;
      closeMessage(); renderNav(); loadList(true);
    });

    document.addEventListener("keydown", function (ev) {
      var tag = (ev.target && ev.target.tagName) || "";
      if (tag === "INPUT" || tag === "TEXTAREA") return;
      if (ev.key === "/") { ev.preventDefault(); $("search").focus(); return; }
      if (ev.key === "Escape") {
        if (!$("user-menu").hidden) { toggleUserMenu(false); return; }
        if (!$("att-viewer").hidden) { closeAttachment(); return; }
        if (state.open) { closeMessage(); renderRows(); }
        return;
      }
      if (state.open) {
        if (ev.key === "u" || ev.key === "j" === false && ev.key === "k") {
          var dir = (ev.key === "k") ? -1 : 1;
          renderThread((state.open.k || 0) + dir);
          return;
        }
        if (ev.key === "j") { renderThread((state.open.k || 0) + 1); return; }
        if (ev.key === "k") { renderThread((state.open.k || 0) - 1); return; }
        if (ev.key === "u") { closeMessage(); renderRows(); return; }
        return;
      }
      if (ev.key === "j") { moveCursor(1); }
      else if (ev.key === "k") { moveCursor(-1); }
      else if (ev.key === "Enter" || ev.key === "o") { if (state.cursor >= 0) openThread(state.cursor); }
      else if (ev.key === "u") { closeMessage(); }
      else if (ev.key === "r") { loadList(true); }
    });

    window.addEventListener("scroll", function () {
      if (state.open) return;
      if (rowsEl.scrollTop + rowsEl.clientHeight > rowsEl.scrollHeight - 200 &&
          state.threads.length < state.total) {
        loadList(false);
      }
    });
  }

  boot();
})();
