// One click on the toolbar button: capture the Reddit post in the current tab
// and save it to Downloads/reddit-captures/ for `reddit-extract --watch`.

const POST_RE = /^https:\/\/(?:www\.|old\.|new\.)?reddit\.com\/r\/([^/]+)\/comments\/([a-z0-9]+)/i;
const FOLDER = "reddit-captures";

chrome.action.onClicked.addListener(async (tab) => {
  const m = tab.url && tab.url.match(POST_RE);
  if (!m) {
    await status(tab.id, "?", "#888", "Open a Reddit post (…/comments/…) first, then click again.");
    return;
  }
  const [, sub, postId] = m;
  await status(tab.id, "…", "#1e6fd9", "Capturing… (big threads take a while)");
  try {
    const [{ result }] = await chrome.scripting.executeScript({
      target: { tabId: tab.id },
      func: capture,
      args: [postId],
    });
    if (!result || result.fatal) throw new Error(result ? result.fatal : "no result from the page");

    const stamp = new Date().toISOString().replace(/[:.]/g, "-");
    const filename = `${FOLDER}/${sub}_${postId}_${stamp}.json`;
    const body = JSON.stringify(result);
    await chrome.downloads.download({
      url: "data:application/json;charset=utf-8," + encodeURIComponent(body),
      filename,
      conflictAction: "uniquify",
      saveAs: false,
    });
    const n = result.comment_count;
    const note = result.errors.length ? ` (${result.errors.length} part(s) failed; see the file)` : "";
    await status(tab.id, result.errors.length ? "!" : "✓", result.errors.length ? "#d98a00" : "#1a8f3c",
      `Saved ${n} comments to Downloads/${filename}${note}`);
  } catch (e) {
    await status(tab.id, "✗", "#c62828", `Capture failed: ${e.message || e}`);
  }
});

async function status(tabId, text, color, title) {
  await chrome.action.setBadgeBackgroundColor({ tabId, color });
  await chrome.action.setBadgeText({ tabId, text });
  await chrome.action.setTitle({ tabId, title });
  if (text !== "…") {
    // A desktop notification, so the result is visible without hovering.
    chrome.notifications.create({
      type: "basic",
      iconUrl: "icon128.png",
      title: text === "✓" ? "Reddit post captured" : text === "!" ? "Captured, with problems" : "Reddit capture",
      message: title,
    });
  }
}

// Runs inside the Reddit tab, so requests go out as that page's own requests.
// Returns a capture bundle: the post's JSON plus the "load more" parts.
async function capture(postId) {
  const MAX_REQUESTS = 150;   // stop expanding after this many requests
  const PAUSE_MS = 1000;      // between requests, to stay polite
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  let requests = 0;

  async function get(path) {
    requests++;
    const r = await fetch(path, { credentials: "include", headers: { Accept: "application/json" } });
    if (!r.ok) throw new Error(`HTTP ${r.status} for ${path}`);
    const ct = r.headers.get("content-type") || "";
    if (!ct.includes("json")) throw new Error(`Reddit sent ${ct || "no content type"} instead of JSON for ${path}`);
    return r.json();
  }

  let listing;
  try {
    listing = await get(`/comments/${postId}.json?limit=500&depth=50&raw_json=1`);
  } catch (e) {
    return { fatal: String(e.message || e) };
  }

  const linkId = `t3_${postId}`;
  const seen = new Set();
  const stubs = [];
  const more = [];
  const threads = [];
  const errors = [];

  const walk = (node) => {
    for (const t of (node && node.data && node.data.children) || []) {
      if (t.kind === "t1") {
        seen.add(t.data.name);
        if (t.data.replies && typeof t.data.replies === "object") walk(t.data.replies);
      } else if (t.kind === "more") {
        stubs.push(t.data);
      }
    }
  };
  walk(listing[1]);

  while (stubs.length && requests < MAX_REQUESTS) {
    const s = stubs.shift();
    try {
      const ids = (s.children || []).filter((id) => !seen.has("t1_" + id));
      if (!s.children || s.children.length === 0 || s.id === "_") {
        // "Continue this thread": load the subtree under the parent comment.
        if (!s.parent_id || !s.parent_id.startsWith("t1_")) continue;
        await sleep(PAUSE_MS);
        const sub = await get(`/comments/${postId}/_/${s.parent_id.slice(3)}.json?limit=500&depth=50&raw_json=1`);
        threads.push({ parent_id: s.parent_id, listing: sub[1] });
        walk(sub[1]);
      } else {
        for (let i = 0; i < ids.length && requests < MAX_REQUESTS; i += 100) {
          await sleep(PAUSE_MS);
          const chunk = ids.slice(i, i + 100).join(",");
          const res = await get(`/api/morechildren.json?api_type=json&raw_json=1&limit_children=false&link_id=${linkId}&children=${chunk}`);
          const things = (res && res.json && res.json.data && res.json.data.things) || [];
          for (const t of things) {
            more.push(t);
            if (t.kind === "t1") seen.add(t.data.name);
            else if (t.kind === "more") stubs.push(t.data);
          }
        }
      }
    } catch (e) {
      errors.push(String(e.message || e));
    }
  }

  return {
    format: "reddit-extract-capture/1",
    post_url: location.href.split("?")[0],
    captured_at: new Date().toISOString(),
    listing,
    more,
    threads,
    unexpanded: stubs.length,
    requests,
    errors,
    comment_count: seen.size,
  };
}
