"""Narrow comparison, keyboard and 200% reflow checks in isolated Chromium tabs.

The 200% case renders a 1280 x 720 physical viewport as 640 x 360 CSS pixels
with DPR 2. This exercises reflow and rasterization, not a real device, pinch
gesture, or changes to browser preferences or the operating system.
"""
import argparse
import hashlib
import json
import re
import struct
import tempfile
from functools import partial
from pathlib import Path
from types import SimpleNamespace

from playwright.sync_api import expect, sync_playwright

from ux_entry_smoke import PHONE, measure, reader
from ux_impact_smoke import comparison
from work_smoke import Ledger, click, fits, ready


CARDS = "#impact-result [data-choice]"
RADIO = CARDS + " input[type=radio]"
NARROW = (320, 844)
ZOOM = (640, 360)


def fit(tab):
    fits(tab, "mobile comparison", None)
    # Check the content, not just the outer document. Clipping an overflowing
    # control or a long, unbroken string must not turn this into a false pass.
    clipped = tab.locator(
        "#impact, #impact-result, #impact-advice, .impact-card, .impact-line, "
        "#impact button, #impact input, #impact select, #impact textarea, #editor footer button"
    ).evaluate_all("""els => {
        const d=document.querySelector('#editor').getBoundingClientRect();
        return els.flatMap(el=>{
            const r=el.getBoundingClientRect();
            if(!r.width || !r.height) return [];
            const cut=el.clientWidth && !el.matches('input,select,textarea') &&
                el.scrollWidth>el.clientWidth+1;
            if (!cut && r.left>=Math.max(0,d.left)-1 && r.right<=Math.min(innerWidth,d.right)+1)
                return [];
            return [[el.id||el.name||el.className,r.left,r.right,el.scrollWidth,el.clientWidth]];
        });
    }""")
    assert not clipped, clipped


def capture(tab, shots, name, physical_size):
    fit(tab)
    png = tab.screenshot(animations="disabled", scale="device")
    rendered = struct.unpack(">II", png[16:24])
    assert rendered == physical_size, (rendered, physical_size)
    if shots:
        (shots / f"mobile-{name}.png").write_bytes(png)


def accessible(locator):
    locator.scroll_into_view_if_needed()
    expect(locator).to_be_in_viewport(ratio=0.98)
    assert locator.evaluate("""el=>{
        const r=el.getBoundingClientRect();
        return el.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));
    }"""), "Control is covered"


def contrast(button):
    # The small action in the risk alert must remain readable. A previous
    # inherited alert color was nearly identical to the button background.
    ratio = button.evaluate("""el=>{
        const style=getComputedStyle(el);
        const luminance = rgb => {
            const [r,g,b] = rgb.match(/[0-9.]+/g).map(v=>Number(v)/255)
                .map(c=>c<=0.04045?c/12.92:((c+0.055)/1.055)**2.4);
            return 0.2126*r + 0.7152*g + 0.0722*b;
        };
        const a=luminance(style.color), b=luminance(style.backgroundColor);
        return (Math.max(a,b)+0.05)/(Math.min(a,b)+0.05);
    }""")
    assert ratio >= 4.5, f"Retry button contrast {ratio:.2f}:1"
    return round(ratio, 2)


def keyboard_choice(tab):
    for tabs in range(25):
        if tab.evaluate("document.activeElement.matches('input[name=choice]')"):
            break
        tab.keyboard.press("Tab")
    else:
        raise AssertionError("Tab did not reach the comparison")
    first = tab.evaluate("document.activeElement.value")
    for arrows in range(4):
        if tab.evaluate("document.activeElement.value==='brief'"):
            break
        tab.keyboard.press("ArrowRight")
    else:
        raise AssertionError("Arrow keys did not reach the recommended option")
    radio = tab.locator("[data-choice=brief] input[type=radio]")
    expect(radio).to_be_focused()
    expect(radio).to_be_in_viewport(ratio=0.98)
    assert radio.evaluate("el=>el.matches(':focus-visible') && getComputedStyle(el).outlineStyle!=='none'")
    tab.keyboard.press("Space")
    expect(radio).to_be_checked()
    expect(tab.locator("#draft-reply")).to_be_visible()
    expect(tab.locator("#submit")).to_be_enabled()
    tab.keyboard.press("Tab")
    jump = tab.locator("#jump-reply")
    if jump.is_visible():
        expect(jump).to_be_focused()
        expect(jump).to_be_in_viewport()
        tab.keyboard.press("Enter")
    expect(tab.locator("#draft-reply")).to_be_focused()
    expect(tab.locator("#draft-reply")).to_be_in_viewport(ratio=0.98)
    return {"tabs": tabs, "arrows": arrows, "first": first, "selected": "brief"}


def all_options(tab, view):
    expected = {"full": ("15:30", "17:15"), "brief": ("15:15", "16:00"),
                "later": ("17:00", "16:00"), "decline": (None, "16:00")}
    assert {x["choice"] for x in view["options"]} == set(expected)
    for option in view["options"]:
        key = option["choice"]
        answer, finish = expected[key]
        card = tab.locator(f"#impact-result [data-choice={key}]")
        assert option["end"] == answer and option["deadlines"][0]["finish"] == finish
        if answer:
            expect(card).to_contain_text(answer)
            expect(card).to_contain_text("回答")
        for token in ("A社", "提案書", finish, "15分遅延" if key == "full" else "期限内"):
            expect(card).to_contain_text(token)
        radio = card.locator("input[type=radio]")
        accessible(radio)
        radio.check()
        expect(tab.locator("#draft-reply")).to_be_visible()
        fit(tab)
        if key == "later":
            expect(tab.locator("#agreement-label")).to_be_visible()
            expect(tab.locator("#submit")).to_be_disabled()
    accessible(tab.locator("#draft-reply"))
    accessible(tab.locator("#submit"))


def details(tab):
    inputs = tab.locator("#impact-inputs")
    if not tab.locator("#impact-inputs [name=requested_by]").is_visible():
        click(tab, "#impact-inputs > summary")
    for key in ("start", "requested_by", "full_min", "brief_min", "later", "requested_date"):
        accessible(inputs.locator(f"[name={key}]"))
    fit(tab)
    return inputs


def recommended(tab, shots, size, zoom):
    rendering = tab.evaluate("[innerWidth,innerHeight,devicePixelRatio]")
    assert rendering == [*size, 2 if zoom else 1], rendering
    launch = tab.locator("#body [data-do=compare-candidate]").first
    launch.focus()
    view = comparison(tab, lambda: tab.keyboard.press("Enter"))
    assert view["recommended"] == "brief" and view["max_safe_min"] == 15
    expect(tab.locator("#impact-advice")).to_contain_text(re.compile(r"最大\s*15分"))
    expect(tab.locator("#impact-advice")).to_contain_text("150分")
    expect(tab.locator("[data-choice=brief]")).to_contain_text("おすすめ")
    expect(tab.locator(RADIO + ":checked")).to_have_count(0)
    expect(tab.locator("#submit")).to_be_disabled()
    if not zoom:
        expect(tab.locator("[data-choice=brief] input[type=radio]")).to_be_in_viewport(ratio=0.98)
    name = "zoom-200" if zoom else "320"
    physical = (1280, 720) if zoom else size
    capture(tab, shots, name, physical)
    keys = keyboard_choice(tab)
    all_options(tab, view)
    controls = details(tab)
    expect(controls.locator("[name=requested_by]")).to_have_value("16:00")
    expect(controls.locator("[name=brief_min]")).to_have_value("15")
    expect(controls.locator("[name=start]")).to_have_value("15:00")
    capture(tab, shots, name + "-conditions", physical)
    tab.keyboard.press("Escape")
    expect(tab.locator("#editor")).to_be_hidden()
    expect(launch).to_be_focused()
    return {"rendering": rendering, "output_pixels": physical, "keyboard": keys,
            "selectable": 4, "horizontal_scroll": False}


def manual(tab, deadline):
    tab.locator("#today-line").fill(f"今日{deadline}までに契約書をレビューする 30分")
    click(tab, "[data-do=preview-entry]")
    return comparison(tab, lambda: click(tab, "#fields [data-do=compare]"))


def no_safe(tab, shots):
    view = manual(tab, "15時10分")
    assert not any(o["safe"] for o in view["options"])
    assert view["max_safe_min"] == 10
    expect(tab.locator("#impact-result")).not_to_contain_text("おすすめ")
    expect(tab.locator("#impact-advice")).to_contain_text("相談")
    expect(tab.locator("#impact-advice")).to_be_in_viewport(ratio=0.98)
    expect(tab.locator("#try-short")).to_be_in_viewport(ratio=0.98)
    expect(tab.locator("[data-choice=brief]")).to_contain_text("5分超過")
    expect(tab.locator("[data-choice=full]")).to_contain_text("20分超過")
    expect(tab.locator("[data-choice=full]")).to_contain_text("15分遅延")
    capture(tab, shots, "no-safe", PHONE)
    ratio = contrast(tab.locator("#try-short"))
    updated = comparison(tab, lambda: click(tab, "#try-short"))
    assert updated["recommended"] == "brief"
    expect(tab.locator("[data-choice=brief]")).to_contain_text("15:10")
    expect(tab.locator("[data-choice=brief]")).to_contain_text("おすすめ")
    expect(tab.locator(RADIO + ":checked")).to_have_count(0)
    expect(tab.locator("#submit")).to_be_disabled()
    capture(tab, shots, "shortened", PHONE)
    return {"safe_initial": 0, "after_explicit_retry_min": 10, "selected": False,
            "retry_button_contrast": ratio}


def missing(tab, shots):
    view = manual(tab, "16時")
    assert not any(o["safe"] or o["can_apply"] for o in view["options"])
    assert view["max_safe_min"] is None
    expect(tab.locator("#impact-result")).not_to_contain_text("おすすめ")
    expect(tab.locator("#impact-advice")).to_contain_text("勤務枠")
    expect(tab.locator("#impact-advice")).to_contain_text("未入力")
    expect(tab.locator("#check-calendar")).to_be_in_viewport(ratio=0.98)
    capture(tab, shots, "unknown", PHONE)
    tab.locator("[data-choice=brief] input[type=radio]").check()
    expect(tab.locator("#submit")).to_be_disabled()
    click(tab, "#check-calendar")
    expect(tab.locator("#dialog-title")).to_contain_text("勤務枠")
    fit(tab)
    comparison(tab, lambda: click(tab, "#calendar-back"))
    controls = details(tab)
    expect(controls.locator("[name=title]")).to_have_value("契約書をレビューする")
    expect(controls.locator("[name=requested_by]")).to_have_value("16:00")
    expect(controls.locator("[name=full_min]")).to_have_value("30")
    return {"safe": 0, "can_register": False, "values_preserved": True}


def run(ledger, browser, shots, case):
    demo = case != "unknown"
    if not demo:
        ledger.cli("add", "見積時間が未入力の仕事")
    size = {"narrow": NARROW, "zoom": ZOOM}.get(case, PHONE)
    if case == "zoom":
        # Configure the density at page creation so Playwright captures the
        # requested device pixels as well as Chromium's CSS viewport.
        browser = SimpleNamespace(new_page=partial(browser.new_page, device_scale_factor=2))
    with ledger.screen(browser, "demo" if demo else "dashboard", width=size[0]) as tab:
        if demo:
            ledger.attach_demo()
        measure(tab, size)
        tab.emulate_media(reduced_motion="reduce")
        with reader(ledger) as conn:
            version = conn.execute("PRAGMA data_version").fetchone()[0]
            if case == "unknown":
                outcome = missing(tab, shots)
            elif case == "no-safe":
                outcome = no_safe(tab, shots)
            else:
                outcome = recommended(tab, shots, size, case == "zoom")
            ready(tab)
            assert conn.execute("PRAGMA data_version").fetchone()[0] == version
            return dict(outcome, ledger_unchanged=True)


def main():
    cases = ["narrow", "zoom", "no-safe", "unknown"]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, default=Path("target/debug/dayloop.exe"))
    parser.add_argument("--case", action="append", choices=cases)
    parser.add_argument("--shots", type=Path)
    opts = parser.parse_args()
    exe = opts.exe.resolve(strict=True)
    if opts.shots:
        opts.shots.mkdir(parents=True, exist_ok=True)
    results = {"sha256": hashlib.sha256(exe.read_bytes()).hexdigest()}
    with sync_playwright() as p:
        browser = p.chromium.launch(headless=True)
        results["chromium"] = browser.version
        try:
            for case in opts.case or cases:
                with tempfile.TemporaryDirectory(prefix="dayloop-mobile-") as root:
                    results[case] = run(Ledger(root, exe), browser, opts.shots, case)
                    print(case, json.dumps(results[case], ensure_ascii=False), flush=True)
        finally:
            browser.close()
    if opts.shots:
        (opts.shots / "mobile-metrics.json").write_text(
            json.dumps(results, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
