// Chạy trong trang mà Claude đang dùng: đọc giao diện, bấm, gõ, và ghi lại lỗi.
// Kết quả là dữ liệu do trang đưa ra, nên phía Rust không tin nó khi quyết định quyền.
(() => {
  const K = Symbol.for("esu.ide");
  if (window[K]) return;
  const MOST = 200, WORDS = 12000;
  let refs = [], last = performance.now(), busy = 0, accept = false, local = false, jobs = [];
  const log = [];
  const put = (level, text) => { log.push({ level, text: String(text).slice(0, 1500), at: Date.now() }); if (log.length > 400) log.splice(0, 100); };
  const show = v => {
    if (typeof v === "string") return v;
    if (v instanceof Error) return v.stack && v.stack.includes(v.message) ? v.stack : `${v}\n${v.stack || ""}`;
    if (v instanceof Element) return `<${v.tagName.toLowerCase()}${v.id ? "#" + v.id : ""}>`;
    try { const s = JSON.stringify(v); return s === undefined ? String(v) : s; } catch { return String(v); }
  };
  for (const k of ["log", "info", "warn", "error", "debug"]) {
    const old = console[k];
    console[k] = function (...a) { put(k, a.map(show).join(" ")); return old.apply(this, a); };
  }
  addEventListener("error", e => {
    const t = e.target;
    if (t && t !== window) put("network", `Không tải được <${t.tagName.toLowerCase()}> ${t.src || t.href || ""}`);
    else put("exception", `${e.message} (${e.filename}:${e.lineno}:${e.colno})`);
  }, true);
  addEventListener("unhandledrejection", e => put("exception", `Promise bị từ chối: ${show(e.reason)}`));

  const calls = (method, url, status, from) => {
    if (!status || status >= 400) put("network", `${method} ${String(url).slice(0, 300)} → ${status || "không tới được"} (${Math.round(performance.now() - from)} ms)`);
  };
  if (window.fetch) {
    const old = window.fetch;
    window.fetch = function (...a) {
      const from = performance.now(), r = a[0], method = ((a[1] && a[1].method) || (r && r.method) || "GET").toUpperCase(), url = r && r.url || r;
      busy++;
      return old.apply(this, a).then(x => { busy--; last = performance.now(); calls(method, url, x.status, from); return x; }, e => { busy--; if (e && e.name !== "AbortError") calls(method, url, 0, from); throw e; });
    };
  }
  const X = XMLHttpRequest.prototype, open = X.open, send = X.send, about = new WeakMap();
  X.open = function (m, u, ...r) { about.set(this, [String(m).toUpperCase(), u]); return open.call(this, m, u, ...r); };
  X.send = function (...a) {
    const from = performance.now(), [m, u] = about.get(this) || ["GET", ""];
    let gone = false;
    busy++;
    this.addEventListener("abort", () => gone = true);
    this.addEventListener("loadend", () => { busy--; last = performance.now(); if (!gone) calls(m, u, this.status, from); });
    try { return send.apply(this, a); } catch (e) { busy--; throw e; }
  };
  // Hộp thoại của trình duyệt chặn cả trang. Trả lời ngay theo ý Claude đã nêu, mặc định là Huỷ.
  window.alert = m => put("dialog", `alert: ${m}`);
  window.confirm = m => { put("dialog", `confirm: ${m} → ${accept ? "OK" : "Huỷ"}`); return accept; };
  window.prompt = (m, d) => { put("dialog", `prompt: ${m} → ${accept ? "giá trị mặc định" : "Huỷ"}`); return accept ? (d ?? "") : null; };

  const seen = new WeakSet();
  const watch = d => { if (d && !seen.has(d)) { seen.add(d); new MutationObserver(() => last = performance.now()).observe(d, { subtree: true, childList: true, attributes: true, characterData: true }); } };
  watch(document);

  const one = (s, n = 120) => String(s || "").replace(/[\s\u200e\u200f]+/g, " ").trim().slice(0, n);
  const inside = f => { try { return f.contentDocument; } catch { return null; } };
  const PRESS = "a[href],area[href],button,input:not([type=hidden]),select,textarea,summary,[contenteditable=''],[contenteditable=true],[onclick],[role=button],[role=link],[role=tab],[role=menuitem],[role=menuitemcheckbox],[role=menuitemradio],[role=checkbox],[role=radio],[role=switch],[role=option],[role=combobox],[role=textbox],[role=searchbox],[role=slider],[role=treeitem],[role=gridcell][tabindex],[tabindex='0']";
  const TELL = "h1,h2,h3,h4,[role=heading],[role=alert],[role=status],[role=dialog],dialog[open],[aria-live=assertive]";

  // Mọi phần tử đáng kể, kể cả trong shadow DOM và khung cùng nguồn.
  const walk = (root, dx, dy, out, frames) => {
    for (const el of root.querySelectorAll("*")) {
      if (el.shadowRoot) { watch(el.shadowRoot); walk(el.shadowRoot, dx, dy, out, frames); }
      if (el.tagName === "IFRAME" || el.tagName === "FRAME") {
        const d = inside(el), r = el.getBoundingClientRect();
        if (d && d.body) { watch(d); walk(d, dx + r.left + el.clientLeft, dy + r.top + el.clientTop, out, frames); } else if (r.width > 20 && r.height > 20) frames.push(one(el.src, 200));
        continue;
      }
      if (el.matches(PRESS)) out.push({ el, dx, dy, press: true }); else if (el.matches(TELL)) out.push({ el, dx, dy, press: false });
    }
  };
  const seenBy = el => {
    if (el.checkVisibility && !el.checkVisibility({ visibilityProperty: true, opacityProperty: true })) {
      // Ô đánh dấu tự vẽ thường giấu ô thật và chỉ hiện nhãn.
      if (!(el.matches("input[type=checkbox],input[type=radio],input[type=file]") && el.labels && el.labels.length)) return null;
    }
    let r = el.getBoundingClientRect();
    if ((r.width < 2 || r.height < 2) && el.labels && el.labels.length) r = el.labels[0].getBoundingClientRect();
    if ((r.width < 1 || r.height < 1) && el.children.length) r = el.children[0].getBoundingClientRect();
    return r.width >= 1 && r.height >= 1 ? r : null;
  };
  const role = el => {
    const r = el.getAttribute("role"), t = el.tagName.toLowerCase();
    if (r) return r;
    if (t === "a" || t === "area") return "link";
    if (t === "input") return { checkbox: "checkbox", radio: "radio", submit: "button", button: "button", reset: "button", image: "button", range: "slider", file: "file" }[el.type] || `input ${el.type}`;
    if (/^h[1-6]$/.test(t)) return t;
    return { select: "select", textarea: "textarea", button: "button", summary: "button", dialog: "dialog" }[t] || (el.isContentEditable ? "textbox" : t);
  };
  const name = el => {
    const doc = el.ownerDocument, by = el.getAttribute("aria-labelledby");
    const from = [
      () => by && by.split(/\s+/).map(i => (el.getRootNode().getElementById?.(i) || doc.getElementById(i))?.textContent).join(" "),
      () => el.getAttribute("aria-label"),
      () => el.labels && [...el.labels].map(l => l.innerText || l.textContent).join(" "),
      () => el.tagName === "INPUT" && /^(submit|button|reset)$/.test(el.type) && (el.value || el.type),
      () => !/^(INPUT|SELECT|TEXTAREA)$/.test(el.tagName) && !el.isContentEditable && (el.innerText || el.textContent),
      () => el.getAttribute("placeholder"), () => el.getAttribute("alt"), () => el.getAttribute("title"),
      () => el.querySelector?.("img[alt],svg title,[aria-label]") && (el.querySelector("img[alt]")?.alt || el.querySelector("svg title")?.textContent || el.querySelector("[aria-label]")?.getAttribute("aria-label")),
      () => el.getAttribute("name"), () => el.id, () => el.tagName === "A" && el.getAttribute("href"),
    ];
    for (const f of from) { const s = one(f()); if (s) return s; }
    return "";
  };
  // Mật khẩu, số thẻ, mã xác thực: không bao giờ đọc ra, và ngoài máy này thì người dùng tự gõ.
  const hush = el => el.type === "password" || /(^|\s)(cc-|current-password|new-password|one-time-code)/.test(el.getAttribute("autocomplete") || "");
  const value = el => {
    if (el.tagName === "SELECT") return one([...el.selectedOptions].map(o => o.text).join(", "));
    if (el.isContentEditable) return one(el.innerText);
    if (!/^(INPUT|TEXTAREA)$/.test(el.tagName) || /^(checkbox|radio|submit|button|reset|image|file)$/.test(el.type)) return "";
    return hush(el) ? (el.value ? "(đã điền, không hiện)" : "") : one(el.value);
  };
  const off = el => el.disabled || el.getAttribute("aria-disabled") === "true" || !!el.closest("fieldset[disabled],[inert]");
  const list = () => {
    const all = [], frames = [], w = innerWidth, h = innerHeight;
    walk(document, 0, 0, all, frames);
    const items = [];
    for (const { el, dx, dy, press } of all) {
      const r = seenBy(el);
      if (!r) continue;
      const n = name(el), x = r.left + dx + r.width / 2, y = r.top + dy + r.height / 2;
      if (!n && !value(el) && !el.matches("input,select,textarea,button,[contenteditable]")) continue;
      // Khung bấm được chỉ bọc một nút cùng tên thì bỏ khung.
      if (press && !el.matches("a,button,input,select,textarea") && el.querySelectorAll(PRESS).length > 3) continue;
      const tags = [];
      if (off(el)) tags.push("tắt");
      if (el.checked || el.getAttribute("aria-checked") === "true") tags.push("đã chọn");
      if (el.getAttribute("aria-selected") === "true" || el.getAttribute("aria-current") && el.getAttribute("aria-current") !== "false") tags.push("đang ở đây");
      const wide = el.getAttribute("aria-expanded"); if (wide) tags.push(wide === "true" ? "đang mở" : "đang đóng");
      if (el.required) tags.push("bắt buộc");
      if (el.matches(":invalid,[aria-invalid=true]") && value(el)) tags.push("chưa hợp lệ");
      if (el === document.activeElement) tags.push("con trỏ ở đây");
      const out = y < 0 ? "trên" : y > h ? "dưới" : x < 0 || x > w ? "ngoài" : "";
      items.push({ el, role: role(el), name: n, value: value(el), x: Math.round(x), y: Math.round(y), tags, out, press });
    }
    return { items, frames: [...new Set(frames)] };
  };
  const about_page = () => {
    const e = document.scrollingElement || document.documentElement;
    return { url: location.href, title: one(document.title, 200), w: innerWidth, h: innerHeight, top: Math.round(e.scrollTop), tall: e.scrollHeight };
  };
  const snapshot = () => {
    let { items, frames } = list();
    const total = items.length;
    if (total > MOST) {
      // Giữ những gì đang nhìn thấy trước, rồi tới phần gần nhất.
      const far = i => i.out ? Math.abs(i.y - innerHeight / 2) + 1e4 : 0;
      const keep = new Set([...items].sort((a, b) => far(a) - far(b)).slice(0, MOST));
      items = items.filter(i => keep.has(i));
    }
    refs = items.map(i => new WeakRef(i.el));
    return { ...about_page(), items: items.map(({ el, press, ...i }) => i), more: total - items.length, frames };
  };
  const text = ({ from = 0 }) => {
    const s = (document.body?.innerText || "").replace(/\n{3,}/g, "\n\n"), all = [s];
    for (const f of document.querySelectorAll("iframe")) { const d = inside(f); if (d?.body?.innerText.trim()) all.push(d.body.innerText); }
    const t = all.join("\n\n");
    return { ...about_page(), text: t.slice(from, from + WORDS), from, total: t.length };
  };

  const find = want => {
    want = String(want).trim();
    if (want.startsWith("css=")) { const el = document.querySelector(want.slice(4)); if (!el) throw Error(`Không có phần tử khớp ${want}`); return el; }
    if (/^#?\d+$/.test(want)) {
      const el = refs[+want.replace("#", "") - 1]?.deref();
      if (el?.isConnected) return el;
      if (refs.length) throw Error(`Phần tử số ${want} không còn trên trang. Gọi browser_read để xem lại.`);
    }
    const low = want.toLowerCase(), { items } = list();
    let hits = items.filter(i => i.name.toLowerCase() === low);
    if (!hits.length) hits = items.filter(i => i.name.toLowerCase().includes(low));
    if (hits.some(i => i.press)) hits = hits.filter(i => i.press);
    // Phần tử lồng nhau cùng tên là một: lấy cái trong cùng.
    hits = hits.filter(i => !hits.some(j => j !== i && i.el.contains(j.el)));
    if (!hits.length) throw Error(`Không thấy "${want}" trên trang. Gọi browser_read để xem lại.`);
    if (hits.length > 1) throw Error(`Có ${hits.length} phần tử khớp "${want}": ${hits.slice(0, 6).map(i => `${i.role} "${i.name.slice(0, 40)}" (${i.x},${i.y})`).join("; ")}. Gọi browser_read rồi dùng số.`);
    return hits[0].el;
  };
  const wait_frame = el => el.ownerDocument.defaultView;
  const aim = el => {
    const box = () => (el.getBoundingClientRect().width < 2 && el.labels?.length ? el.labels[0] : el).getBoundingClientRect();
    let r = box();
    const win = wait_frame(el);
    if (r.top < 0 || r.left < 0 || r.bottom > win.innerHeight || r.right > win.innerWidth) { el.scrollIntoView({ block: "center", inline: "nearest", behavior: "instant" }); r = box(); }
    return [Math.min(Math.max(r.left + r.width / 2, 0), win.innerWidth - 1), Math.min(Math.max(r.top + r.height / 2, 0), win.innerHeight - 1)];
  };
  const top_at = (root, x, y) => { let e = root.elementFromPoint(x, y); while (e?.shadowRoot) { const n = e.shadowRoot.elementFromPoint(x, y); if (!n || n === e) break; e = n; } return e; };
  const over = (a, b) => { for (let n = b; n; n = n.parentNode || n.host) if (n === a) return true; return false; };
  const mouse = (el, type, x, y, more = {}) => {
    const w = wait_frame(el), C = type.startsWith("pointer") ? w.PointerEvent : w.MouseEvent;
    return el.dispatchEvent(new C(type, { bubbles: !/enter|leave/.test(type), cancelable: true, composed: true, view: w, clientX: x, clientY: y, detail: 1, pointerId: 1, isPrimary: true, pointerType: "mouse", ...more }));
  };
  const hover = (el, x, y) => { for (const t of ["pointerover", "pointerenter", "mouseover", "mouseenter", "pointermove", "mousemove"]) mouse(el, t, x, y); };
  const click = (el, x, y, twice) => {
    if (off(el)) throw Error("Phần tử này đang bị tắt nên không bấm được.");
    if (el.type === "file") throw Error("Ô chọn file phải do người dùng tự bấm và chọn.");
    const label = el.labels?.[0], hit = top_at(el.ownerDocument, x, y);
    if (hit && !over(el, hit) && !over(hit, el) && !(label && over(label, hit))) throw Error(`Phần tử đang bị ${role(hit)} "${name(hit).slice(0, 50)}" che. Đóng thứ đang che hoặc cuộn trang rồi thử lại.`);
    const at = hit && over(el, hit) ? hit : el;
    hover(at, x, y);
    for (let n = 1; n <= (twice ? 2 : 1); n++) {
      mouse(at, "pointerdown", x, y, { buttons: 1, detail: n });
      if (mouse(at, "mousedown", x, y, { buttons: 1, detail: n })) { const f = at.closest?.("a[href],button,input,select,textarea,summary,[tabindex],[contenteditable]") || el; f.focus?.({ preventScroll: true }); }
      mouse(at, "pointerup", x, y, { detail: n });
      mouse(at, "mouseup", x, y, { detail: n });
      if (at.click) at.click(); else mouse(at, "click", x, y, { detail: n });
    }
    if (twice) mouse(at, "dblclick", x, y, { detail: 2 });
  };
  const set = (el, v) => {
    const w = wait_frame(el), P = el.tagName === "TEXTAREA" ? w.HTMLTextAreaElement : w.HTMLInputElement;
    // Dùng hàm gốc của trình duyệt để React và các thư viện khác nhận ra thay đổi.
    Object.getOwnPropertyDescriptor(P.prototype, "value").set.call(el, v);
  };
  const type = (el, s, add) => {
    if (off(el) || el.readOnly) throw Error("Ô này đang bị tắt hoặc chỉ đọc.");
    if (hush(el) && !local) throw Error("Ô mật khẩu, thẻ hoặc mã xác thực trên trang này phải do người dùng tự gõ. Hãy nhờ họ điền ngay trong tab rồi tiếp tục.");
    el.focus({ preventScroll: true });
    if (el.isContentEditable) {
      const d = el.ownerDocument;
      if (!add) d.execCommand("selectAll");
      if (!d.execCommand("insertText", false, s)) { el.textContent = (add ? el.textContent : "") + s; el.dispatchEvent(new InputEvent("input", { bubbles: true, data: s, inputType: "insertText" })); }
      return;
    }
    if (!/^(INPUT|TEXTAREA)$/.test(el.tagName)) throw Error(`Không gõ được vào ${role(el)}.`);
    const w = wait_frame(el), next = (add ? el.value : "") + s;
    el.dispatchEvent(new w.InputEvent("beforeinput", { bubbles: true, cancelable: true, composed: true, data: s, inputType: "insertText" }));
    set(el, next);
    if (el.value !== next && next) throw Error(`Ô ${el.type} không nhận "${s}". Với ngày giờ hãy dùng dạng 2026-01-31 hoặc 08:30.`);
    el.dispatchEvent(new w.InputEvent("input", { bubbles: true, composed: true, data: s, inputType: "insertText" }));
    el.dispatchEvent(new w.Event("change", { bubbles: true }));
  };
  const NAMES = { enter: "Enter", esc: "Escape", escape: "Escape", tab: "Tab", space: " ", backspace: "Backspace", delete: "Delete", up: "ArrowUp", down: "ArrowDown", left: "ArrowLeft", right: "ArrowRight", home: "Home", end: "End", pageup: "PageUp", pagedown: "PageDown" };
  const press = combo => {
    const parts = combo.split("+").map(s => s.trim()).filter(Boolean), raw = parts.pop() || "+", key = NAMES[raw.toLowerCase()] || raw;
    const has = (...n) => parts.some(p => n.includes(p.toLowerCase()));
    let el = document.activeElement || document.body;
    while (el.shadowRoot?.activeElement || el.tagName === "IFRAME" && inside(el)?.activeElement) el = el.shadowRoot?.activeElement || inside(el).activeElement;
    const w = wait_frame(el), code = key === " " ? "Space" : /^[a-z]$/i.test(key) ? "Key" + key.toUpperCase() : /^\d$/.test(key) ? "Digit" + key : key;
    const nums = { Enter: 13, Escape: 27, Tab: 9, " ": 32, Backspace: 8, Delete: 46, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40 };
    const o = { key, code, keyCode: nums[key] || key.toUpperCase().charCodeAt(0), which: nums[key] || key.toUpperCase().charCodeAt(0), bubbles: true, cancelable: true, composed: true, ctrlKey: has("ctrl", "control"), metaKey: has("cmd", "meta"), altKey: has("alt", "option"), shiftKey: has("shift") };
    const go = el.dispatchEvent(new w.KeyboardEvent("keydown", o)), plain = !o.ctrlKey && !o.metaKey && !o.altKey;
    // Phím do script tạo không có tác dụng mặc định, nên làm thay những cái hay dùng.
    if (go && plain) {
      const box = /^(INPUT|TEXTAREA)$/.test(el.tagName) || el.isContentEditable;
      const toggle = el.matches("button,summary,[role=button],input[type=checkbox],input[type=radio],input[type=submit],input[type=button]");
      if (key === "Enter") {
        if (toggle || el.matches("a[href]")) el.click();
        else if (el.tagName === "TEXTAREA") type(el, "\n", true);
        else if (el.isContentEditable) el.ownerDocument.execCommand("insertParagraph");
        else if (el.form) { const b = el.form.querySelector("button:not([type]),button[type=submit],input[type=submit]"); if (b) { if (!b.disabled) b.click(); } else el.form.requestSubmit(); }
      } else if (key === "Tab") {
        const all = [...document.querySelectorAll("a[href],button,input:not([type=hidden]),select,textarea,summary,[tabindex],[contenteditable=true]")].filter(e => e.tabIndex >= 0 && !off(e) && seenBy(e));
        const i = all.indexOf(el), n = all[(i + (o.shiftKey ? -1 : 1) + all.length) % all.length]; n?.focus();
      } else if (key === " " && toggle) el.click();
      else if (key === "Escape" && document.querySelector("dialog[open]")) { const d = [...document.querySelectorAll("dialog[open]")].pop(); if (d.dispatchEvent(new Event("cancel", { cancelable: true }))) d.close(); }
      else if (box && key === "Backspace") { if (el.isContentEditable) el.ownerDocument.execCommand("delete"); else type(el, el.value.slice(0, -1)); }
      else if (box && key.length === 1) type(el, key, true);
      else if (/^(PageUp|PageDown|Home|End)$/.test(key)) { const e = document.scrollingElement; e.scrollTo({ top: { PageUp: e.scrollTop - innerHeight * .9, PageDown: e.scrollTop + innerHeight * .9, Home: 0, End: e.scrollHeight }[key], behavior: "instant" }); }
    }
    el.dispatchEvent(new w.KeyboardEvent("keyup", o));
    return key === " " ? "Space" : key;
  };
  const scroll = (el, dir, pages) => {
    const can = e => { const s = e.ownerDocument.defaultView.getComputedStyle(e), y = /up|down/.test(dir); return y ? e.scrollHeight > e.clientHeight + 2 && /auto|scroll|overlay/.test(s.overflowY) : e.scrollWidth > e.clientWidth + 2 && /auto|scroll|overlay/.test(s.overflowX); };
    let box = el || top_at(document, innerWidth / 2, innerHeight / 2);
    while (box && !(box instanceof Element && can(box))) box = box.parentNode || box.host;
    box = box || document.scrollingElement || document.documentElement;
    const [x, y] = [box.scrollLeft, box.scrollTop], d = pages * .85;
    box.scrollBy({ left: { left: -1, right: 1 }[dir] * d * box.clientWidth || 0, top: { up: -1, down: 1 }[dir] * d * (box === document.scrollingElement ? innerHeight : box.clientHeight) || 0, behavior: "instant" });
    if (box.scrollLeft === x && box.scrollTop === y) throw Error("Đã tới cuối, không cuộn thêm được.");
  };
  const act = a => {
    accept = !!a.accept_dialog;
    // Hành động có thể mở hộp thoại sau đó một chút.
    setTimeout(() => accept = false, 3000);
    last = performance.now();
    if (a.action === "press") return { did: press(a.key || "") };
    const el = a.target != null && String(a.target).trim() ? find(a.target) : null;
    if (a.action === "scroll") {
      if (el && !a.direction) el.scrollIntoView({ block: "center", behavior: "instant" }); else scroll(el, a.direction || "down", Math.min(Math.max(+a.pages || 1, .1), 20));
      return { did: el ? name(el) : "" };
    }
    let at = el, x = +a.x, y = +a.y;
    if (!at) {
      if (!(x >= 0 && y >= 0 && x <= innerWidth && y <= innerHeight)) throw Error(`Thiếu target, hoặc x và y nằm trong khung ${innerWidth}×${innerHeight}.`);
      at = top_at(document, x, y);
      const f = at?.tagName === "IFRAME" && inside(at), r = f && at.getBoundingClientRect();
      if (f) { x -= r.left; y -= r.top; at = top_at(f, x, y); }
      if (!at) throw Error("Không có gì ở điểm đó.");
    } else [x, y] = aim(at);
    const did = name(at) || role(at);
    switch (a.action) {
      case "click": click(at, x, y, a.double); break;
      case "hover": hover(top_at(at.ownerDocument, x, y) || at, x, y); break;
      case "type": {
        const box = at.matches("input,textarea,[contenteditable]") ? at : at.closest("[contenteditable]") || at.querySelector("input,textarea,[contenteditable]") || at.control || at;
        type(box, String(a.text ?? ""), !!a.append);
        if (a.submit) press("Enter");
        break;
      }
      case "select": {
        if (at.tagName !== "SELECT") throw Error(`Đây là ${role(at)}, không phải danh sách chọn. Hãy bấm để mở nó rồi bấm mục cần chọn.`);
        const w = String(a.text ?? "").trim().toLowerCase(), all = [...at.options];
        const o = all.find(o => o.text.trim().toLowerCase() === w || o.value.toLowerCase() === w) || all.find(o => o.text.toLowerCase().includes(w));
        if (!o || !w) throw Error(`Không có mục "${a.text ?? ""}". Các mục: ${all.slice(0, 40).map(o => o.text.trim()).join(", ")}`);
        o.selected = true;
        for (const t of ["input", "change"]) at.dispatchEvent(new Event(t, { bubbles: true }));
        break;
      }
      default: throw Error(`Không có thao tác ${a.action}`);
    }
    return { did };
  };
  const api = {
    snapshot, text, act,
    quiet: () => ({ ms: Math.round(performance.now() - last), busy, ready: document.readyState === "complete" }),
    has: ({ text }) => ({ has: (document.body?.innerText || "").toLowerCase().includes(String(text).toLowerCase()) }),
    log: ({ clear }) => { const all = log.slice(); if (clear) log.length = 0; return { ...about_page(), log: all }; },
    eval: ({ script }) => {
      if (!local) throw Error("Chỉ chạy được script trên trang của máy này.");
      const v = (0, eval)(script);
      if (!v || typeof v.then !== "function") return { value: show(v).slice(0, 20000) };
      const job = { done: false };
      jobs.push(job);
      v.then(r => { job.done = true; job.value = show(r).slice(0, 20000); }, e => { job.done = true; job.error = show(e); });
      return { job: jobs.length - 1 };
    },
    job: ({ id }) => jobs[id] || { done: true, error: "Trang đã tải lại" },
  };
  Object.defineProperty(window, K, { value: (fn, a, near) => { local = near; return api[fn](a); } });
})();
