"""Slides with real text boxes, real shapes and four simple animations.

    import astryn_slides as slides
    deck = slides.Deck()
    deck.title_slide("Title", "Subtitle")
    s = deck.bullets("Why", ["Faster", "Cheaper"])
    s.animate("body", effect="fade", start="click")
    f = deck.flowchart("Flow", [("a", "Start"), ("b", "Done")], [("a", "b")])
    f.animate("a", "wipe"); f.animate("b", "fly", start="after")
    t = deck.table("Numbers", [["Item", "Cost"], ["A", "1"]])
    p = deck.picture("Chart", "chart.png")
    deck.save("deck.pptx")

Effects: appear, fade, wipe, fly. Starts: click, with, after.
"""

from lxml import etree
from pptx import Presentation
from pptx.dml.color import RGBColor
from pptx.enum.shapes import MSO_CONNECTOR, MSO_SHAPE
from pptx.enum.text import PP_ALIGN
from pptx.oxml.ns import qn
from pptx.util import Emu, Inches, Pt

WIDTH, HEIGHT = Inches(13.333), Inches(7.5)
MARGIN = Inches(0.6)
TOP = Inches(1.7)
BODY_WIDTH = WIDTH - 2 * MARGIN
BODY_HEIGHT = HEIGHT - TOP - MARGIN
INK = RGBColor(0x1F, 0x23, 0x2A)
FILL = RGBColor(0xE8, 0xEE, 0xF8)
EDGE = RGBColor(0x2F, 0x5D, 0xA8)

# preset id, preset subtype
EFFECTS = {"appear": (1, 0), "fade": (10, 0), "wipe": (22, 8), "fly": (2, 4)}
STARTS = {"click": "clickEffect", "with": "withEffect", "after": "afterEffect"}
DURATION = 500


def _place(shape, left, top, width, height):
    shape.left, shape.top, shape.width, shape.height = (
        Emu(left), Emu(top), Emu(width), Emu(height))


class Slide:
    def __init__(self, slide, parts):
        self.slide = slide
        #: Shapes that can be animated, by name.
        self.parts = parts
        self._animations = []

    def animate(self, part, effect="appear", start="click"):
        """Animate one part: "title", "body", "table", "picture" or a flowchart node."""
        if effect not in EFFECTS:
            raise ValueError(f"effect must be one of {', '.join(EFFECTS)}")
        if start not in STARTS:
            raise ValueError(f"start must be one of {', '.join(STARTS)}")
        if part not in self.parts:
            raise ValueError(f"this slide has {', '.join(self.parts)}, not {part}")
        self._animations.append((self.parts[part], effect, start))
        return self


class Deck:
    def __init__(self):
        self.prs = Presentation()
        self.prs.slide_width, self.prs.slide_height = WIDTH, HEIGHT
        self.slides = []

    def _slide(self, title, layout=5):
        slide = self.prs.slides.add_slide(self.prs.slide_layouts[layout])
        heading = slide.shapes.title
        heading.text = str(title)
        _place(heading, MARGIN, Inches(0.4), BODY_WIDTH, Inches(1.1))
        heading.text_frame.word_wrap = True
        for paragraph in heading.text_frame.paragraphs:
            paragraph.font.size = Pt(34)
        made = Slide(slide, {"title": heading})
        self.slides.append(made)
        return made

    def title_slide(self, title, subtitle=""):
        made = self._slide(title, layout=0)
        _place(made.parts["title"], MARGIN, Inches(2.2), BODY_WIDTH, Inches(1.8))
        sub = made.slide.placeholders[1]
        sub.text = str(subtitle)
        _place(sub, MARGIN, Inches(4.3), BODY_WIDTH, Inches(1.2))
        made.parts["subtitle"] = sub
        return made

    def bullets(self, title, items):
        made = self._slide(title, layout=1)
        body = made.slide.placeholders[1]
        _place(body, MARGIN, TOP, BODY_WIDTH, BODY_HEIGHT)
        frame = body.text_frame
        frame.word_wrap = True
        for i, item in enumerate(items):
            paragraph = frame.paragraphs[0] if i == 0 else frame.add_paragraph()
            paragraph.text = str(item)
            paragraph.font.size = Pt(24)
        made.parts["body"] = body
        return made

    def picture(self, title, path):
        made = self._slide(title)
        shape = made.slide.shapes.add_picture(path, MARGIN, TOP)
        scale = min(BODY_WIDTH / shape.width, BODY_HEIGHT / shape.height)
        width, height = int(shape.width * scale), int(shape.height * scale)
        _place(shape, (WIDTH - width) // 2, TOP, width, height)
        made.parts["picture"] = shape
        return made

    def table(self, title, rows):
        if not rows or not rows[0]:
            raise ValueError("a table needs at least one row and one column")
        made = self._slide(title)
        columns = max(len(r) for r in rows)
        frame = made.slide.shapes.add_table(
            len(rows), columns, MARGIN, TOP, BODY_WIDTH, Inches(0.5) * len(rows))
        for r, row in enumerate(rows):
            for c, value in enumerate(row):
                frame.table.cell(r, c).text = str(value)
        made.parts["table"] = frame
        return made

    def flowchart(self, title, nodes, edges):
        """nodes: [(id, label)], edges: [(from_id, to_id)], drawn top to bottom."""
        made = self._slide(title)
        ids = [n for n, _ in nodes]
        if len(set(ids)) != len(ids):
            raise ValueError("node ids must be different")
        level = {n: 0 for n in ids}
        # Longest path from a start; the bound stops a loop from running on.
        for _ in ids:
            for a, b in edges:
                if level[a] < len(ids) - 1:
                    level[b] = max(level[b], level[a] + 1)
        levels = [[n for n in ids if level[n] == i] for i in sorted(set(level.values()))]
        labels = dict(nodes)
        row_height = BODY_HEIGHT // len(levels)
        height = min(Inches(0.9), int(row_height * 0.65))
        shapes = {}
        for row, members in enumerate(levels):
            slot = BODY_WIDTH // len(members)
            width = min(Inches(3.2), int(slot * 0.85))
            for column, node in enumerate(members):
                shape = made.slide.shapes.add_shape(
                    MSO_SHAPE.ROUNDED_RECTANGLE,
                    MARGIN + slot * column + (slot - width) // 2,
                    TOP + row_height * row, width, height)
                shape.fill.solid()
                shape.fill.fore_color.rgb = FILL
                shape.line.color.rgb = EDGE
                shape.text_frame.word_wrap = True
                shape.text_frame.text = str(labels[node])
                paragraph = shape.text_frame.paragraphs[0]
                paragraph.alignment = PP_ALIGN.CENTER
                paragraph.font.size = Pt(18)
                paragraph.font.color.rgb = INK
                shapes[node] = shape
        for a, b in edges:
            down = level[b] > level[a]
            start, end = shapes[a], shapes[b]
            line = made.slide.shapes.add_connector(MSO_CONNECTOR.STRAIGHT, 0, 0, 0, 0)
            # Connection sites: 0 top, 1 left, 2 bottom, 3 right.
            if down:
                line.begin_connect(start, 2)
                line.end_connect(end, 0)
            elif level[b] < level[a]:
                line.begin_connect(start, 1)
                line.end_connect(end, 1)
            else:
                rightwards = end.left > start.left
                line.begin_connect(start, 3 if rightwards else 1)
                line.end_connect(end, 1 if rightwards else 3)
            line.line.color.rgb = EDGE
            line.line.width = Pt(2)
            props = line.line._get_or_add_ln()
            arrow = etree.SubElement(props, qn("a:tailEnd"))
            arrow.set("type", "triangle")
        made.parts.update(shapes)
        return made

    def save(self, path):
        for made in self.slides:
            if made._animations:
                _write_timing(made.slide, made._animations)
        self.prs.save(path)


def _el(parent, tag, **attrs):
    node = etree.SubElement(parent, qn(tag))
    for key, value in attrs.items():
        node.set(key, str(value))
    return node


class _Ids:
    def __init__(self):
        self.last = 0

    def next(self):
        self.last += 1
        return self.last


def _condition(ctn, delay):
    _el(_el(ctn, "p:stCondLst"), "p:cond", delay=delay)


def _behaviour(parent, ids, spid, attr=None, dur=DURATION, **extra):
    behaviour = _el(parent, "p:cBhvr", **extra)
    ctn = _el(behaviour, "p:cTn", id=ids.next(), dur=dur, fill="hold")
    _el(_el(behaviour, "p:tgtEl"), "p:spTgt", spid=spid)
    if attr:
        _el(_el(behaviour, "p:attrNameLst"), "p:attrName").text = attr
    return ctn


def _effect(children, ids, spid, effect, start):
    preset, subtype = EFFECTS[effect]
    ctn = _el(_el(children, "p:par"), "p:cTn", id=ids.next(), presetID=preset,
              presetClass="entr", presetSubtype=subtype, fill="hold", grpId=0,
              nodeType=STARTS[start])
    _condition(ctn, 0)
    body = _el(ctn, "p:childTnLst")
    show = _el(body, "p:set")
    _condition(_behaviour(show, ids, spid, "style.visibility", dur=1), 0)
    _el(_el(show, "p:to"), "p:strVal", val="visible")
    if effect in ("fade", "wipe"):
        anim = _el(body, "p:animEffect", transition="in",
                   filter="fade" if effect == "fade" else "wipe(left)")
        _behaviour(anim, ids, spid)
    elif effect == "fly":
        for axis, begin in (("ppt_x", "#ppt_x"), ("ppt_y", "1+#ppt_h/2")):
            anim = _el(body, "p:anim", calcmode="lin", valueType="num")
            _behaviour(anim, ids, spid, axis, additive="base")
            values = _el(anim, "p:tavLst")
            for moment, value in ((0, begin), (100000, f"#{axis}")):
                tav = _el(values, "p:tav", tm=moment)
                _el(_el(tav, "p:val"), "p:strVal", val=value)


def _write_timing(slide, animations):
    # Clicks, each a list of steps that follow one another, each a list of effects.
    clicks = []
    for shape, effect, start in animations:
        item = (shape, effect, start)
        if not clicks or start == "click":
            clicks.append([[item]])
        elif start == "after":
            clicks[-1].append([item])
        else:
            clicks[-1][-1].append(item)

    ids = _Ids()
    timing = etree.SubElement(slide._element, qn("p:timing"))
    root = _el(_el(_el(timing, "p:tnLst"), "p:par"), "p:cTn", id=ids.next(),
               dur="indefinite", restart="never", nodeType="tmRoot")
    sequence = _el(_el(root, "p:childTnLst"), "p:seq", concurrent=1, nextAc="seek")
    main = _el(sequence, "p:cTn", id=ids.next(), dur="indefinite", nodeType="mainSeq")
    groups = _el(main, "p:childTnLst")
    for steps in clicks:
        outer = _el(_el(groups, "p:par"), "p:cTn", id=ids.next(), fill="hold")
        conditions = _el(outer, "p:stCondLst")
        _el(conditions, "p:cond", delay="indefinite")
        # A first effect that doesn't wait for a click starts with the slide.
        if steps[0][0][2] != "click":
            begin = _el(conditions, "p:cond", evt="onBegin", delay=0)
            _el(begin, "p:tn", val=2)
        inner = _el(outer, "p:childTnLst")
        delay = 0
        for step in steps:
            ctn = _el(_el(inner, "p:par"), "p:cTn", id=ids.next(), fill="hold")
            _condition(ctn, delay)
            children = _el(ctn, "p:childTnLst")
            for shape, effect, start in step:
                _effect(children, ids, shape.shape_id, effect, start)
            delay += DURATION
    for tag, event in (("p:prevCondLst", "onPrev"), ("p:nextCondLst", "onNext")):
        condition = _el(_el(sequence, tag), "p:cond", evt=event, delay=0)
        _el(_el(condition, "p:tgtEl"), "p:sldTgt")
    builds = _el(timing, "p:bldLst")
    listed = set()
    for shape, _, _ in animations:
        # Only shapes with their own text have a build entry.
        if shape.has_text_frame and shape.shape_id not in listed:
            listed.add(shape.shape_id)
            _el(builds, "p:bldP", spid=shape.shape_id, grpId=0, animBg=1)
    if not listed:
        timing.remove(builds)
