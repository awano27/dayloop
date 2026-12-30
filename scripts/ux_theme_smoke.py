"""Check that every page is readable in the light and the dark colour scheme. Local synthetic data only."""
import argparse
import tempfile
from pathlib import Path

from playwright.sync_api import expect, sync_playwright
from work_smoke import Ledger, chromium, click, page, ready

PAGES = ["today", "inbox", "wait", "forecast", "report", "retro", "decisions", "jobs", "rules", "settings"]

# Reports text whose contrast against the nearest painted background is under the limit.
AUDIT = """limit => {
  const parse = text => {
    const m = text.match(/rgba?\\(([^)]+)\\)/);
    if (!m) return [0, 0, 0, 0];
    const p = m[1].split(/[,\\s\\/]+/).filter(Boolean).map(Number);
    return [p[0], p[1], p[2], p.length > 3 ? p[3] : 1];
  };
  const over = (top, under) => {
    const a = top[3] + under[3] * (1 - top[3]);
    return a ? [0, 1, 2].map(i => (top[i] * top[3] + under[i] * under[3] * (1 - top[3])) / a).concat(a) : [0, 0, 0, 0];
  };
  const light = c => {
    const f = v => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
    return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]);
  };
  const canvas = parse(getComputedStyle(document.documentElement).backgroundColor);
  const behind = el => {
    let colour = [0, 0, 0, 0], painted = false;
    for (let node = el; node; node = node.parentElement) {
      const style = getComputedStyle(node);
      if (style.backgroundImage !== 'none') painted = true;
      colour = over(colour, parse(style.backgroundColor));
      if (colour[3] > 0.99) break;
    }
    return {colour: over(colour, canvas), painted};
  };
  const scope = document.querySelector('dialog[open]') || document.body;
  const found = [];
  const walker = document.createTreeWalker(scope, NodeFilter.SHOW_TEXT);
  for (let text = walker.nextNode(); text; text = walker.nextNode()) {
    const el = text.parentElement;
    if (!text.data.trim() || !el.checkVisibility({opacityProperty: true, visibilityProperty: true})) continue;
    if (el.closest(':disabled,[hidden],.sr-only,option,script,style')) continue;
    if (scope === document.body && el.closest('dialog')) continue;
    const box = el.getBoundingClientRect();
    if (!box.width || !box.height) continue;
    const style = getComputedStyle(el), back = behind(el);
    if (back.painted) continue;
    const ink = over(parse(style.color), back.colour);
    const [hi, lo] = [light(ink), light(back.colour)].sort((a, b) => b - a);
    const ratio = (hi + 0.05) / (lo + 0.05);
    if (ratio < limit) found.push(`${ratio.toFixed(2)} <${el.tagName.toLowerCase()} class="${el.className}"> ${text.data.trim().slice(0, 24)}`);
  }
  return {found: [...new Set(found)], canvas: light(canvas),
    panels: [...document.querySelectorAll('#body section, #body .stat, .rail, dialog[open]')].map(s => light(parse(getComputedStyle(s).backgroundColor)))};
}"""


FAILED = []


def audit(tab, scheme, where, shots):
    tab.emulate_media(color_scheme=scheme)
    tab.wait_for_timeout(300)  # buttons fade between colours
    result = tab.evaluate(AUDIT, 4.5)
    FAILED.extend(f"{scheme} {where}: {line}" for line in result["found"])
    if scheme == "dark":
        assert result["canvas"] < 0.02 and all(p < 0.12 for p in result["panels"]), (where, result["canvas"], result["panels"])
    else:
        assert result["canvas"] > 0.8, (where, result["canvas"])
    if shots:
        tab.screenshot(path=str(shots / f"theme-{scheme}-{where}.png"), full_page=True)


def every_page(ledger, browser, shots):
    with ledger.screen(browser, "demo") as tab:
        for key in PAGES:
            page(tab, key)
            tab.evaluate("document.querySelectorAll('#body details').forEach(d=>{d.open=true;})")
            for scheme in ("light", "dark"):
                audit(tab, scheme, key, shots)
        tab.emulate_media(color_scheme="light")


def dialogs(ledger, browser, shots):
    with ledger.screen(browser, "demo") as tab:
        openers = {"new": "#create", "impact": ".consult button", "plan": "#body [data-do=preview-day]",
                   "task": ".item.task [data-do=edit-task]", "closing": "#body [data-do=closure]"}
        for name, opener in openers.items():
            click(tab, opener)
            expect(tab.locator("#editor")).to_be_visible()
            for scheme in ("light", "dark"):
                audit(tab, scheme, "dialog-" + name, shots)
            tab.emulate_media(color_scheme="light")
            for _ in range(3):
                if not tab.locator("#editor").is_visible():
                    break
                tab.keyboard.press("Escape")
                ready(tab)
            expect(tab.locator("#editor")).to_be_hidden()


def narrow_menu(ledger, browser, shots):
    with ledger.screen(browser, "demo", width=390) as tab:
        for scheme in ("light", "dark"):
            audit(tab, scheme, "narrow", shots)
        tab.emulate_media(color_scheme="light")


def palette(ledger, browser, shots):
    with ledger.screen(browser, "demo") as tab:
        tab.keyboard.press("Control+k")
        expect(tab.locator("#palette")).to_be_visible()
        for scheme in ("light", "dark"):
            audit(tab, scheme, "palette", shots)
        tab.keyboard.press("Escape")
        expect(tab.locator("#palette")).to_be_hidden()
        tab.evaluate("document.activeElement.blur()")
        tab.keyboard.press("?")
        expect(tab.locator("#editor")).to_be_visible()
        for scheme in ("light", "dark"):
            audit(tab, scheme, "keys", shots)
        tab.emulate_media(color_scheme="light")


CASES = [every_page, dialogs, narrow_menu, palette]

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--case", action="append", choices=[case.__name__ for case in CASES])
    parser.add_argument("--shots", type=Path)
    args = parser.parse_args()
    if args.shots:
        args.shots.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as playwright:
        browser = chromium(playwright)
        for case in CASES:
            if args.case and case.__name__ not in args.case:
                continue
            with tempfile.TemporaryDirectory(prefix="dayloop-theme-") as root:
                case(Ledger(root, str(args.exe.resolve())), browser, args.shots)
            assert not FAILED, "\n".join(["low contrast"] + FAILED)
            print("ok", case.__name__)
        browser.close()
