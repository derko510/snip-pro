(function () {
  "use strict";

  var reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  var FONT = '"Bahnschrift", "Barlow", "Segoe UI", system-ui, sans-serif';
  var C = {
    signal: "#2E8BFF", fill: "#1A6FE0", ink: "#FFFFFF", panel: "#1C1C1F", title: "#232327",
    edge: "#3A3A3F", text: "#F5F5F5", dim: "#8E8E93", rival: "#6B6B72"
  };

  /* ---------------- Hero: live W x H readout on the headline frame ---------------- */
  (function hero() {
    var frame = document.getElementById("heroFrame");
    var out = document.getElementById("heroSize");
    if (!frame || !out) return;
    function update() {
      var r = frame.getBoundingClientRect();
      out.textContent = Math.round(r.width) + " × " + Math.round(r.height);
    }
    update();
    if ("ResizeObserver" in window) new ResizeObserver(update).observe(frame);
    else window.addEventListener("resize", update);
  })();

  /* ---------------- Demo video: degrade to the styled frame if missing ---------------- */
  (function video() {
    var v = document.getElementById("demoVideo");
    var f = document.getElementById("videoFrame");
    if (!v || !f) return;
    function ready() { f.classList.add("is-ready"); f.classList.remove("is-missing"); }
    function missing() { if (!f.classList.contains("is-ready")) f.classList.add("is-missing"); }
    v.addEventListener("loadeddata", ready);
    v.addEventListener("loadedmetadata", ready);
    v.addEventListener("error", missing);
    if (v.readyState >= 1) ready();
    else if (v.error || v.networkState === 3) missing();
    if (reduceMotion) {
      v.removeAttribute("autoplay");
      v.autoplay = false;
      v.pause();
      v.controls = true;
    }
  })();

  /* ---------------- Interactive snip demo ---------------- */
  (function demo() {
    var desk = document.getElementById("desk");
    var screen = document.getElementById("deskScreen");
    var snip = document.getElementById("snip");
    var layer = document.getElementById("snipLayer");
    var tip = document.getElementById("snipTip");
    var tryBtn = document.getElementById("tryBtn");
    var closeBtn = document.getElementById("snipClose");
    var toast = document.getElementById("toast");
    var toastThumb = document.getElementById("toastThumb");
    var toastMeta = document.getElementById("toastMeta");
    var toastClose = document.getElementById("toastClose");
    var live = document.getElementById("snipLive");
    var modeBtns = Array.prototype.slice.call(snip.querySelectorAll(".snip__mode"));
    if (!desk || !screen || !layer) return;

    var sctx = screen.getContext("2d");
    var lctx = layer.getContext("2d");
    var W = 0, H = 0, dpr = 1;
    var wins = [];            // window rects, back to front
    var caretOn = true;
    var blinkTimer = null;
    var inView = false;

    var snipping = false, mode = "rect";
    var dragging = false, start = null, sel = null, hover = null;
    var returnFocus = null;
    var toastTimer = null;

    /* ---- drawing the fake desktop ---- */
    function rr(ctx, x, y, w, h, r) {
      ctx.beginPath();
      ctx.moveTo(x + r, y);
      ctx.arcTo(x + w, y, x + w, y + h, r);
      ctx.arcTo(x + w, y + h, x, y + h, r);
      ctx.arcTo(x, y + h, x, y, r);
      ctx.arcTo(x, y, x + w, y, r);
      ctx.closePath();
    }

    function layout() {
      var tb = W < 520 ? 36 : 40;
      if (W < 520) {
        wins = [
          { name: "Notes", x: W * 0.05, y: H * 0.05, w: W * 0.9, h: H * 0.38 },
          { name: "Latency", x: W * 0.05, y: H * 0.47, w: W * 0.9, h: H * 0.39 }
        ];
      } else {
        wins = [
          { name: "Notes", x: W * 0.05, y: H * 0.08, w: W * 0.42, h: H * 0.56 },
          { name: "Latency", x: W * 0.41, y: H * 0.24, w: W * 0.53, h: H * 0.56 }
        ];
      }
      wins.forEach(function (w) { w.x = Math.round(w.x); w.y = Math.round(w.y); w.w = Math.round(w.w); w.h = Math.round(w.h); });
      return tb;
    }

    function drawWindow(ctx, win, title) {
      ctx.save();
      ctx.shadowColor = "rgba(0,0,0,0.45)";
      ctx.shadowBlur = 24;
      ctx.shadowOffsetY = 8;
      rr(ctx, win.x, win.y, win.w, win.h, 8);
      ctx.fillStyle = C.panel;
      ctx.fill();
      ctx.restore();
      ctx.save();
      rr(ctx, win.x, win.y, win.w, win.h, 8);
      ctx.clip();
      ctx.fillStyle = C.title;
      ctx.fillRect(win.x, win.y, win.w, 32);
      ctx.fillStyle = C.text;
      ctx.font = "500 13px " + FONT;
      ctx.textBaseline = "middle";
      ctx.fillText(title, win.x + 14, win.y + 16);
      // caption buttons
      ctx.strokeStyle = C.dim;
      ctx.lineWidth = 1.2;
      var bx = win.x + win.w - 22;
      ctx.beginPath(); ctx.moveTo(bx - 4, win.y + 12); ctx.lineTo(bx + 4, win.y + 20); ctx.moveTo(bx + 4, win.y + 12); ctx.lineTo(bx - 4, win.y + 20); ctx.stroke();
      ctx.strokeRect(bx - 34, win.y + 12.5, 8, 7);
      ctx.beginPath(); ctx.moveTo(bx - 72, win.y + 16.5); ctx.lineTo(bx - 64, win.y + 16.5); ctx.stroke();
      ctx.restore();
      rr(ctx, win.x + 0.5, win.y + 0.5, win.w - 1, win.h - 1, 8);
      ctx.strokeStyle = C.edge;
      ctx.lineWidth = 1;
      ctx.stroke();
    }

    function drawNotes(ctx, win) {
      drawWindow(ctx, win, "Notes.txt");
      ctx.save();
      ctx.beginPath(); ctx.rect(win.x, win.y + 32, win.w, win.h - 32); ctx.clip();
      var lines = [
        ["600 16px ", C.text, "Release checklist"],
        ["400 13px ", "#C9C9CE", "Build the release exe with cargo"],
        ["400 13px ", "#C9C9CE", "Run the stress test overnight"],
        ["400 13px ", "#C9C9CE", "Snip the results table for the README"],
        ["400 13px ", "#C9C9CE", "Upload SnipPro.exe to the release"],
        ["400 13px ", "#C9C9CE", "Ask: does Win+Shift+S still work?"]
      ];
      var x = win.x + 18, y = win.y + 58;
      ctx.textBaseline = "alphabetic";
      for (var i = 0; i < lines.length; i++) {
        if (y > win.y + win.h - 10) break;
        ctx.font = lines[i][0] + FONT;
        ctx.fillStyle = lines[i][1];
        if (i > 0) {
          // checkbox
          ctx.strokeStyle = i < 3 ? C.signal : C.edge;
          ctx.lineWidth = 1.4;
          ctx.strokeRect(x + 0.5, y - 10.5, 11, 11);
          if (i < 3) {
            ctx.fillStyle = C.signal; ctx.fillRect(x + 0.5, y - 10.5, 11, 11);
            ctx.strokeStyle = "#fff"; ctx.beginPath(); ctx.moveTo(x + 3, y - 5); ctx.lineTo(x + 5.5, y - 2.5); ctx.lineTo(x + 9.5, y - 8); ctx.stroke();
            ctx.fillStyle = lines[i][1];
          }
          ctx.fillText(lines[i][2], x + 20, y);
        } else {
          ctx.fillText(lines[i][2], x, y);
        }
        var last = i === lines.length - 1;
        if (last && caretOn) {
          var tw = ctx.measureText(lines[i][2]).width;
          ctx.fillStyle = C.text;
          ctx.fillRect(x + 20 + tw + 2, y - 12, 1.5, 15);
        }
        y += i === 0 ? 30 : 25;
      }
      ctx.restore();
    }

    function drawChart(ctx, win) {
      drawWindow(ctx, win, "Latency, ms");
      var pad = 22;
      var cx = win.x + pad + 26, cy = win.y + 32 + pad, cw = win.w - pad * 2 - 26, ch = win.h - 32 - pad * 2 - 22;
      if (cw < 40 || ch < 40) return;
      ctx.save();
      ctx.font = "400 11px " + FONT;
      ctx.fillStyle = C.dim;
      ctx.strokeStyle = "#2A2A2D";
      ctx.lineWidth = 1;
      ctx.textBaseline = "middle";
      ctx.textAlign = "right";
      var R = window.SNIP_RESULTS, data, labels = ["open", "open p95", "clip", "clip p95"];
      var ks = ["overlayP50", "overlayP95", "clipP50", "clipP95"];
      if (R && R.windows && R.snippro && ks.some(function (k) { return +R.windows[k] > 0; })) {
        data = ks.map(function (k) { return [+R.windows[k] || 0, +R.snippro[k] || 0]; });
      } else {
        data = [[300, 120], [420, 160], [560, 330], [680, 400]];   // illustrative only
      }
      var top = Math.max.apply(null, data.map(function (d) { return Math.max(d[0], d[1]); }));
      var step = Math.max(50, Math.ceil(top / 3 / 50) * 50), scaleMax = step * 3;
      for (var g = 0; g <= 3; g++) {
        var gy = Math.round(cy + ch - (ch * g) / 3) + 0.5;
        ctx.beginPath(); ctx.moveTo(cx, gy); ctx.lineTo(cx + cw, gy); ctx.stroke();
        ctx.fillText(String(g * step), cx - 6, gy);
      }
      var groupW = cw / data.length;
      var bw = Math.max(6, Math.min(26, groupW * 0.28));
      ctx.textAlign = "center";
      for (var i = 0; i < data.length; i++) {
        var gx = cx + groupW * i + groupW / 2;
        for (var j = 0; j < 2; j++) {
          var hgt = (data[i][j] / scaleMax) * ch;
          ctx.fillStyle = j ? C.signal : C.rival;
          var bx = gx + (j ? 2 : -bw - 2);
          ctx.fillRect(bx, cy + ch - hgt, bw, hgt);
        }
        ctx.fillStyle = C.dim;
        ctx.fillText(labels[i], gx, cy + ch + 14);
      }
      ctx.restore();
    }

    function drawTaskbar(ctx, tb) {
      var y = H - tb;
      ctx.fillStyle = "rgba(24,24,28,0.94)";
      ctx.fillRect(0, y, W, tb);
      ctx.fillStyle = "#2A2A2D";
      ctx.fillRect(0, y, W, 1);
      var n = 5, s = 22, gap = 14;
      var total = n * s + (n - 1) * gap;
      var x0 = Math.round(W / 2 - total / 2), iy = Math.round(y + (tb - s) / 2);
      var colors = [null, "#3A3A3F", "#F2C14E", "#2E8BFF", "#4CC38A"];
      for (var i = 0; i < n; i++) {
        var x = x0 + i * (s + gap);
        if (i === 0) {
          ctx.fillStyle = C.signal;
          var q = 9.5;
          ctx.fillRect(x + 1, iy + 1, q, q); ctx.fillRect(x + 1 + q + 1, iy + 1, q, q);
          ctx.fillRect(x + 1, iy + 1 + q + 1, q, q); ctx.fillRect(x + 1 + q + 1, iy + 1 + q + 1, q, q);
        } else {
          rr(ctx, x, iy, s, s, 5);
          ctx.fillStyle = colors[i];
          ctx.fill();
        }
      }
      var now = new Date();
      var hh = now.getHours(), mm = now.getMinutes();
      var t = ((hh + 11) % 12 + 1) + ":" + (mm < 10 ? "0" : "") + mm + (hh < 12 ? " AM" : " PM");
      if (W >= 420) {
        ctx.fillStyle = C.text;
        ctx.font = "400 12px " + FONT;
        ctx.textAlign = "right";
        ctx.textBaseline = "middle";
        ctx.fillText(t, W - 14, y + tb / 2);
        ctx.textAlign = "left";
      }
    }

    function drawDesk() {
      var ctx = sctx;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      var g = ctx.createLinearGradient(0, 0, W, H);
      g.addColorStop(0, "#071226");
      g.addColorStop(0.55, "#0E2A52");
      g.addColorStop(1, "#17457F");
      ctx.fillStyle = g;
      ctx.fillRect(0, 0, W, H);
      var bloom = ctx.createRadialGradient(W * 0.78, H * 0.12, 0, W * 0.78, H * 0.12, Math.max(W, H) * 0.7);
      bloom.addColorStop(0, "rgba(46,139,255,0.35)");
      bloom.addColorStop(1, "rgba(46,139,255,0)");
      ctx.fillStyle = bloom;
      ctx.fillRect(0, 0, W, H);
      var tb = layout();
      drawNotes(ctx, wins[0]);
      drawChart(ctx, wins[1]);
      drawTaskbar(ctx, tb);
    }

    function resize() {
      var r = desk.getBoundingClientRect();
      W = Math.max(1, Math.round(r.width));
      H = Math.max(1, Math.round(r.height));
      dpr = Math.min(window.devicePixelRatio || 1, 2);
      [screen, layer].forEach(function (c) { c.width = Math.round(W * dpr); c.height = Math.round(H * dpr); });
      if (snipping) cancel();
      drawDesk();
    }

    function startBlink() {
      if (reduceMotion || blinkTimer || snipping || !inView) return;
      blinkTimer = setInterval(function () { caretOn = !caretOn; drawDesk(); }, 600);
    }
    function stopBlink() { clearInterval(blinkTimer); blinkTimer = null; }

    /* ---- overlay ---- */
    function drawLayer() {
      var ctx = lctx;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, W, H);
      var r = mode === "window" ? hover : sel;
      ctx.fillStyle = "rgba(0,0,0," + (120 / 255).toFixed(3) + ")";
      ctx.beginPath();
      ctx.rect(0, 0, W, H);
      if (r && r.w > 0 && r.h > 0) ctx.rect(r.x, r.y, r.w, r.h);
      ctx.fill("evenodd");
      if (!r || r.w <= 0 || r.h <= 0) return;

      ctx.strokeStyle = C.signal;
      ctx.lineWidth = 1;
      ctx.strokeRect(r.x + 0.5, r.y + 0.5, Math.max(0, r.w - 1), Math.max(0, r.h - 1));
      var arm = Math.min(16, r.w / 2, r.h / 2), t = 3;
      ctx.fillStyle = C.signal;
      // four corner brackets
      ctx.fillRect(r.x - 1, r.y - 1, arm, t); ctx.fillRect(r.x - 1, r.y - 1, t, arm);
      ctx.fillRect(r.x + r.w + 1 - arm, r.y - 1, arm, t); ctx.fillRect(r.x + r.w + 1 - t, r.y - 1, t, arm);
      ctx.fillRect(r.x - 1, r.y + r.h + 1 - t, arm, t); ctx.fillRect(r.x - 1, r.y + r.h + 1 - arm, t, arm);
      ctx.fillRect(r.x + r.w + 1 - arm, r.y + r.h + 1 - t, arm, t); ctx.fillRect(r.x + r.w + 1 - t, r.y + r.h + 1 - arm, t, arm);

      // W x H readout
      var label = Math.round(r.w) + " × " + Math.round(r.h);
      ctx.font = "600 12px " + FONT;
      var tw = ctx.measureText(label).width + 14, th = 22;
      var lx = r.x + r.w - tw, ly = r.y + r.h + 8;
      if (ly + th > H - 4) ly = r.y + r.h - th - 8;
      if (ly < 4) ly = 4;
      lx = Math.max(4, Math.min(lx, W - tw - 4));
      rr(ctx, lx, ly, tw, th, 4);
      ctx.fillStyle = C.fill;
      ctx.fill();
      ctx.fillStyle = C.ink;
      ctx.textBaseline = "middle";
      ctx.textAlign = "center";
      ctx.fillText(label, lx + tw / 2, ly + th / 2 + 0.5);
      ctx.textAlign = "left";
    }

    var tips = { rect: "Drag to select an area", window: "Click a window to snip it", full: "" };

    function setMode(m) {
      mode = m;
      snip.setAttribute("data-mode", m);
      modeBtns.forEach(function (b) { b.setAttribute("aria-pressed", String(b.getAttribute("data-mode") === m)); });
      sel = null; hover = null; dragging = false;
      tip.textContent = tips[m] || "";
      tip.hidden = !tips[m];
      if (m === "full") { finish({ x: 0, y: 0, w: W, h: H }); return; }
      drawLayer();
    }

    function begin() {
      if (snipping) return;
      returnFocus = document.activeElement;
      hideToast();
      stopBlink();
      caretOn = true;
      drawDesk();               // the frozen frame
      snipping = true;
      desk.classList.add("is-snipping");
      snip.hidden = false;
      setMode("rect");
      var active = snip.querySelector('.snip__mode[aria-pressed="true"]');
      if (active) active.focus({ preventScroll: true });
      live.textContent = "Snipping. Drag to select an area, or press Escape to cancel.";
    }

    function end() {
      snipping = false; dragging = false; sel = null; hover = null;
      snip.hidden = true;
      desk.classList.remove("is-snipping");
      lctx.setTransform(1, 0, 0, 1, 0, 0);
      lctx.clearRect(0, 0, layer.width, layer.height);
      startBlink();
    }

    function cancel() {
      if (!snipping) return;
      end();
      live.textContent = "Snip cancelled.";
      restoreFocus();
    }

    function restoreFocus() {
      var target = returnFocus && document.contains(returnFocus) && returnFocus !== document.body ? returnFocus : tryBtn;
      if (target && target.focus) target.focus({ preventScroll: true });
    }

    function finish(r) {
      var x = Math.max(0, Math.round(r.x)), y = Math.max(0, Math.round(r.y));
      var w = Math.min(W - x, Math.round(r.w)), h = Math.min(H - y, Math.round(r.h));
      if (w < 2 || h < 2) return;
      var crop = document.createElement("canvas");
      crop.width = Math.round(w * dpr);
      crop.height = Math.round(h * dpr);
      crop.getContext("2d").drawImage(screen, Math.round(x * dpr), Math.round(y * dpr), crop.width, crop.height, 0, 0, crop.width, crop.height);
      end();

      // Put it on the real clipboard too, where the browser allows it.
      try {
        if (navigator.clipboard && window.ClipboardItem) {
          var blob = new Promise(function (res) { crop.toBlob(res, "image/png"); });
          navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]).catch(function () {});
        }
      } catch (e) { /* clipboard is a bonus */ }

      showToast(crop, w, h);
      restoreFocus();
    }

    function showToast(crop, w, h) {
      var url = crop.toDataURL("image/png");
      toastThumb.textContent = "";
      var img = document.createElement("img");
      img.alt = "Your snip, " + w + " by " + h + " pixels";
      img.src = url;
      toastThumb.appendChild(img);
      toastThumb.href = url;
      var d = new Date();
      var stamp = d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate()) + " " + pad(d.getHours()) + pad(d.getMinutes()) + pad(d.getSeconds());
      toastThumb.setAttribute("download", "Snip " + stamp + ".png");
      toastMeta.textContent = w + " × " + h + ". Click the image to download it.";
      toast.hidden = false;
      // restart the entrance animation
      toast.style.animation = "none"; void toast.offsetWidth; toast.style.animation = "";
      live.textContent = "Copied to clipboard and saved. " + w + " by " + h + " pixels.";
      clearTimeout(toastTimer);
      toastTimer = setTimeout(hideToast, 7000);
    }
    function hideToast() { clearTimeout(toastTimer); toast.hidden = true; }
    function pad(n) { return (n < 10 ? "0" : "") + n; }

    function point(e) {
      var r = layer.getBoundingClientRect();
      return {
        x: Math.max(0, Math.min(W, (e.clientX - r.left) * (W / r.width))),
        y: Math.max(0, Math.min(H, (e.clientY - r.top) * (H / r.height)))
      };
    }

    function windowAt(p) {
      for (var i = wins.length - 1; i >= 0; i--) {
        var w = wins[i];
        if (p.x >= w.x && p.x <= w.x + w.w && p.y >= w.y && p.y <= w.y + w.h) return w;
      }
      return { x: 0, y: 0, w: W, h: H };   // the desktop itself
    }

    /* ---- input ---- */
    layer.addEventListener("pointerdown", function (e) {
      if (e.button !== 0) return;
      e.preventDefault();
      var p = point(e);
      if (mode === "window") { hover = windowAt(p); drawLayer(); return; }
      if (mode !== "rect") return;
      dragging = true;
      start = p;
      sel = { x: p.x, y: p.y, w: 0, h: 0 };
      tip.hidden = true;
      try { layer.setPointerCapture(e.pointerId); } catch (err) {}
      drawLayer();
    });

    layer.addEventListener("pointermove", function (e) {
      var p = point(e);
      if (mode === "window") {
        var w = windowAt(p);
        if (w !== hover) { hover = w; drawLayer(); }
        return;
      }
      if (!dragging) return;
      sel = {
        x: Math.min(start.x, p.x), y: Math.min(start.y, p.y),
        w: Math.abs(p.x - start.x), h: Math.abs(p.y - start.y)
      };
      drawLayer();
    });

    layer.addEventListener("pointerup", function (e) {
      if (e.button !== 0) return;
      if (mode === "window" && hover) { finish(hover); return; }
      if (!dragging) return;
      dragging = false;
      if (sel && sel.w >= 4 && sel.h >= 4) finish(sel);
      else { sel = null; tip.hidden = false; drawLayer(); }
    });

    layer.addEventListener("pointercancel", function () {
      dragging = false; sel = null; tip.hidden = !tips[mode]; drawLayer();
    });

    layer.addEventListener("pointerleave", function () {
      if (mode === "window" && !dragging) { hover = null; drawLayer(); }
    });

    // Right-click cancels (via the contextmenu event, so the browser menu never shows).
    desk.addEventListener("contextmenu", function (e) {
      if (!snipping) return;
      e.preventDefault();
      if (!dragging) cancel();   // touch long-press can fire this mid-drag
    });


    modeBtns.forEach(function (b) {
      b.addEventListener("click", function () { setMode(b.getAttribute("data-mode")); });
    });
    closeBtn.addEventListener("click", cancel);
    tryBtn.addEventListener("click", begin);
    toastClose.addEventListener("click", function () { hideToast(); tryBtn.focus(); });

    function isTyping(el) {
      return el && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));
    }

    document.addEventListener("keydown", function (e) {
      if (snipping && e.key === "Escape") { e.preventDefault(); cancel(); return; }
      if (snipping && e.key === "Tab") {
        // keep focus inside the snip toolbar while it's open
        var f = modeBtns.concat([closeBtn]);
        var i = f.indexOf(document.activeElement);
        e.preventDefault();
        var next = e.shiftKey ? (i <= 0 ? f.length - 1 : i - 1) : (i + 1) % f.length;
        f[next].focus();
        return;
      }
      var isS = (e.key || "").toLowerCase() === "s" || e.code === "KeyS";
      if (isS && e.shiftKey && (e.ctrlKey || e.metaKey) && !e.altKey && !isTyping(e.target)) {
        e.preventDefault();
        if (snipping) return;
        var r = desk.getBoundingClientRect();
        var visible = r.top >= -r.height * 0.25 && r.bottom <= window.innerHeight + r.height * 0.25;
        if (!visible) {
          desk.scrollIntoView({ block: "center", behavior: reduceMotion ? "auto" : "smooth" });
          setTimeout(function () { resize(); begin(); }, reduceMotion ? 0 : 450);
        } else {
          begin();
        }
      }
    });

    if ("IntersectionObserver" in window) {
      new IntersectionObserver(function (entries) {
        inView = entries[0].isIntersecting;
        if (inView) startBlink(); else stopBlink();
      }).observe(desk);
    } else { inView = true; startBlink(); }

    if ("ResizeObserver" in window) {
      var lastW = 0, lastH = 0;
      new ResizeObserver(function () {
        var r = desk.getBoundingClientRect();
        if (Math.round(r.width) === lastW && Math.round(r.height) === lastH) return;
        lastW = Math.round(r.width); lastH = Math.round(r.height);
        resize();
      }).observe(desk);
    } else {
      window.addEventListener("resize", resize);
    }
    resize();
    // Web fonts may arrive after the first paint of the canvas.
    if (document.fonts && document.fonts.ready) document.fonts.ready.then(function () { if (!snipping) drawDesk(); });
  })();

  /* ---------------- Benchmark ---------------- */
  (function bench() {
    var body = document.getElementById("benchBody");
    var section = document.getElementById("benchmark");
    var R = window.SNIP_RESULTS;
    if (!body || !R || !R.windows || !R.snippro) return;
    var keys = ["overlayP50", "overlayP95", "clipP50", "clipP95"];
    var hasData = keys.some(function (k) { return +R.windows[k] > 0 || +R.snippro[k] > 0; });
    if (!hasData) return;   // keep the "not published yet" message

    var runs = +R.runsPerTool || 0;
    var tools = [
      { key: "windows", name: "Windows Snipping Tool", cls: "is-win" },
      { key: "snippro", name: "Snip Pro", cls: "is-pro" }
    ];

    function el(tag, cls, text) {
      var n = document.createElement(tag);
      if (cls) n.className = cls;
      if (text != null) n.textContent = text;
      return n;
    }
    function num(v) { return Math.round(+v || 0).toLocaleString("en-US"); }

    body.textContent = "";

    // context line
    var when = "";
    if (R.date) {
      var d = new Date(R.date + "T00:00:00");
      if (!isNaN(d)) when = d.toLocaleDateString("en-US", { month: "long", day: "numeric", year: "numeric" });
    }
    var ctx = el("p", "bench__note");
    ctx.textContent = (when ? "Run on " + when + ", " : "") + num(runs) + " snips per tool." + (R.note ? " " + R.note : "");
    body.appendChild(ctx);

    // success tally
    var tally = el("div", "tally");
    tools.forEach(function (t) {
      var s = R[t.key];
      var box = el("div", "tally__item " + t.cls);
      box.appendChild(el("p", "tally__name", t.name));
      var big = el("strong", "tally__big", num(s.ok));
      big.appendChild(el("small", null, " / " + num(runs) + " snips worked"));
      box.appendChild(big);
      var crashes = +s.crashes || 0;
      var sub = (crashes === 0 ? "No crashes" : num(crashes) + (crashes === 1 ? " crash" : " crashes")) +
        (+s.overlayMax > 0 ? ". Slowest overlay " + num(s.overlayMax) + " ms." : ".");
      box.appendChild(el("p", "tally__sub", sub));
      tally.appendChild(box);
    });
    body.appendChild(tally);

    // legend
    var legend = el("div", "legend");
    legend.setAttribute("aria-hidden", "true");
    tools.forEach(function (t) {
      var s = el("span", t.cls);
      s.appendChild(el("i"));
      s.appendChild(document.createTextNode(t.name));
      legend.appendChild(s);
    });

    function chart(title, desc, rows) {
      var wrap = el("div", "chart");
      wrap.appendChild(el("h3", null, title));
      wrap.appendChild(el("p", null, desc));
      var max = 0;
      rows.forEach(function (row) { tools.forEach(function (t) { max = Math.max(max, +R[t.key][row.k] || 0); }); });
      var grid = el("div", "chart__grid");
      rows.forEach(function (row) {
        var g = el("div", "chart__group");
        g.setAttribute("role", "group");
        g.setAttribute("aria-label", title + ", " + row.label);
        g.appendChild(el("p", "chart__label", row.label));
        tools.forEach(function (t) {
          var v = +R[t.key][row.k] || 0;
          var bar = el("div", "bar " + t.cls);
          var fill = el("span", "bar__fill");
          fill.style.width = "calc((100% - 6.5rem) * " + (max ? v / max : 0).toFixed(4) + ")";
          fill.setAttribute("aria-hidden", "true");
          var val = el("span", "bar__val", num(v) + " ms ");
          val.appendChild(el("span", null, t.key === "snippro" ? "Snip Pro" : "Windows"));
          bar.appendChild(fill);
          bar.appendChild(val);
          g.appendChild(bar);
        });
        grid.appendChild(g);
      });
      wrap.appendChild(grid);
      return wrap;
    }

    var charts = el("div", "bench__body");
    charts.appendChild(legend);
    charts.appendChild(chart(
      "Selection overlay appears",
      "Time from pressing Win+Shift+S until the selection overlay is on screen. Shorter is better.",
      [{ k: "overlayP50", label: "Median" }, { k: "overlayP95", label: "95th percentile" }]
    ));
    charts.appendChild(chart(
      "Snip is on the clipboard",
      "Time until the finished image can be pasted. Shorter is better.",
      [{ k: "clipP50", label: "Median" }, { k: "clipP95", label: "95th percentile" }]
    ));
    body.appendChild(charts);

    if (section && "IntersectionObserver" in window && !reduceMotion) {
      var io = new IntersectionObserver(function (entries) {
        if (entries[0].isIntersecting) { section.classList.add("is-visible"); io.disconnect(); }
      }, { threshold: 0.25 });
      io.observe(charts);
    }
  })();
})();
