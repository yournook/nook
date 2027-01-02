import SwiftUI
import UIKit

/// What an agent prints. The core says what each row looks like, and this draws it.
struct TerminalView: UIViewRepresentable {
    @Environment(\.dynamicTypeSize) private var typeSize
    let talk: TalkModel
    let name: String
    @Binding var isFollowing: Bool
    let onCopy: () -> Void
    var onTap: () -> Void = {}

    func makeUIView(context: Context) -> TerminalScroll {
        let scroll = TerminalScroll(core: talk.core)
        talk.terminal = scroll
        return scroll
    }

    func updateUIView(_ scroll: TerminalScroll, context: Context) {
        scroll.onFollow = { if isFollowing != $0 { isFollowing = $0 } }
        scroll.onCopy = onCopy
        scroll.onTap = onTap
        scroll.canvas.accessibilityLabel = name
        scroll.setTextSize(typeSize)
    }
}

/// How large the cells are. They have the size of text that the person has chosen, as long as there
/// is room for what the agent needs.
private struct Grid: Equatable {
    static let fewest: CGFloat = 40
    /// Of the font, to its size.
    static let cell: CGFloat = 0.6
    static let line: CGFloat = 1.32
    static let inset: CGFloat = 12

    var size: CGFloat
    var cell: CGFloat { size * Self.cell }
    var row: CGFloat

    /// `columns` is how wide the agent draws, if that is more than there is room for: another screen
    /// has typed last.
    init(wanted: CGFloat, width: CGFloat, columns: CGFloat, scale: CGFloat) {
        let room = max(1, width - 2 * Self.inset)
        let usual = min(min(max(wanted, 11), 20), room / Self.fewest / Self.cell)
        let all = room / max(columns, 1) / Self.cell
        size = columns > (room / (usual * Self.cell)).rounded(.down) ? max(6, min(usual, all)) : usual
        row = (size * Self.line * scale).rounded() / scale
    }
}

/// It scrolls through all rows that are kept, and has only those that are in sight.
final class TerminalScroll: UIScrollView, UIScrollViewDelegate {
    let canvas: TerminalCanvas
    var onFollow: (Bool) -> Void = { _ in }
    var onCopy: () -> Void = {}
    var onTap: () -> Void = {}

    private let core: TalkScreen
    private let drawn = DrawnRows()
    private var wanted: CGFloat = 13
    private var grid = Grid(wanted: 13, width: 390, columns: 1, scale: 3)
    private var columns: CGFloat = 1
    private var start: UInt64 = 0
    private var end: UInt64 = 0
    private var isFollowing = true { didSet { if isFollowing != oldValue { onFollow(isFollowing) } } }
    private var room: (UInt16, UInt16) = (0, 0)
    static let inset = Grid.inset
    private let wheel = UIPanGestureRecognizer()
    private var wheelRest: CGFloat = 0
    private var anchor: StretchView?

    init(core: TalkScreen) {
        self.core = core
        canvas = TerminalCanvas(grid: grid)
        super.init(frame: .zero)
        delegate = self
        alwaysBounceVertical = true
        contentInsetAdjustmentBehavior = .never
        contentInset.top = Grid.inset / 2
        keyboardDismissMode = .interactive
        backgroundColor = UIColor(Palette.card)
        addSubview(canvas)
        canvas.scroll = self
        wheel.addTarget(self, action: #selector(turnWheel))
        wheel.isEnabled = false
        addGestureRecognizer(wheel)
        let press = UILongPressGestureRecognizer(target: self, action: #selector(choose))
        press.minimumPressDuration = 0.35
        addGestureRecognizer(press)
        addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(tap)))
        registerForTraitChanges([UITraitUserInterfaceStyle.self]) { (scroll: TerminalScroll, _) in
            scroll.pull()
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("made in code") }

    func setTextSize(_ size: DynamicTypeSize) {
        let traits = UITraitCollection(preferredContentSizeCategory: UIContentSizeCategory(size))
        let scaled = UIFontMetrics.default.scaledValue(for: 13, compatibleWith: traits)
        guard scaled != wanted else { return }
        wanted = scaled
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.width > 1, bounds.height > 1 else { return }
        measure()
        place()
    }

    /// The agent hears how much room there is in the usual size, whoever has typed last.
    private func measure() {
        let scale = max(1, traitCollection.displayScale)
        let usual = Grid(wanted: wanted, width: bounds.width, columns: 1, scale: scale)
        let count = { (room: CGFloat, each: CGFloat) in UInt16(min(max(1, room / each), 999)) }
        let now = (
            count(bounds.height - Grid.inset, usual.row),
            count(bounds.width - 2 * Grid.inset, usual.cell)
        )
        if now != room {
            room = now
            core.setRoom(rows: now.0, columns: now.1)
        }
        let next = Grid(wanted: wanted, width: bounds.width, columns: columns, scale: scale)
        if next != grid {
            let first = contentOffset.y / grid.row
            grid = next
            canvas.set(next)
            resize()
            if !isFollowing { read(at: first * next.row) }
            pull()
        }
    }

    private func resize() {
        let width = max(bounds.width, columns * grid.cell + 2 * Grid.inset)
        let height = CGFloat(end - start) * grid.row + Grid.inset / 2
        let size = CGSize(width: width.rounded(.down), height: height)
        if contentSize != size { contentSize = size }
    }

    private var bottom: CGFloat { max(-contentInset.top, contentSize.height - bounds.height) }

    /// The canvas stays where the screen is, and the rows go past it.
    private func place() {
        if isFollowing, !isTracking, contentOffset.y != bottom { contentOffset.y = bottom }
        let frame = CGRect(x: 0, y: contentOffset.y, width: contentSize.width, height: bounds.height)
        if canvas.frame != frame { canvas.frame = frame }
        canvas.top = contentOffset.y
        canvas.setNeedsDisplay()
    }

    /// Takes what is new.
    func pull() {
        guard bounds.width > 1 else { return }
        let count = UInt32((bounds.height / grid.row).rounded(.up)) + 2
        let first = start + UInt64(max(0, contentOffset.y / grid.row))
        let from = isFollowing ? nil : first
        let colors = TalkColors.now(traitCollection)
        guard let picture = core.picture(drawn: drawn, from: from, count: count, colors: colors)
        else { return }
        let gone = picture.start > start ? picture.start - start : 0
        (start, end) = (picture.start, picture.end)
        wheel.isEnabled = picture.takesWheel
        isScrollEnabled = !picture.takesWheel
        if picture.takesWheel { isFollowing = true }
        canvas.take(picture, count: UInt64(count))
        if columns != CGFloat(picture.columns) {
            columns = CGFloat(picture.columns)
            setNeedsLayout()
        }
        resize()
        // What the person reads stays where it is while the oldest rows go. A screen that was cleared
        // can have fewer.
        if !isFollowing, gone > 0 || (contentOffset.y > bottom && !isTracking && !isDecelerating) {
            read(at: contentOffset.y - CGFloat(gone) * grid.row)
        }
        place()
    }

    /// Where the person was, as far as it is still there. At the end, they follow it again.
    private func read(at y: CGFloat) {
        contentOffset.y = min(max(-contentInset.top, y), bottom)
        isFollowing = contentOffset.y >= bottom - 1
    }

    /// Back to what is printed now.
    func follow() {
        isFollowing = true
        canvas.selection = nil
        pull()
    }

    func scrollViewDidScroll(_ scrollView: UIScrollView) {
        guard isTracking || isDecelerating else { return }
        isFollowing = contentOffset.y >= bottom - 1
        pull()
    }

    @objc private func turnWheel(_ pan: UIPanGestureRecognizer) {
        if pan.state == .began { wheelRest = 0 }
        wheelRest += pan.translation(in: self).y / grid.row
        pan.setTranslation(.zero, in: self)
        let rows = wheelRest.rounded(.towardZero)
        guard rows != 0 else { return }
        wheelRest -= rows
        let at = pan.location(in: canvas)
        core.turnWheel(
            rows: Int32(-rows), column: UInt16(max(0, (at.x - Grid.inset) / grid.cell)),
            row: UInt16(max(0, at.y / grid.row))
        )
    }

    private func cell(at point: CGPoint) -> SpotView {
        let row = min(max(0, point.y / grid.row), CGFloat(max(end - start, 1) - 1))
        let column = min(max(0, (point.x - Grid.inset) / grid.cell), columns)
        return SpotView(row: start + UInt64(row), column: UInt16(column))
    }

    /// The word under the finger, and then as far as it is pulled. It is copied at the end.
    @objc private func choose(_ press: UILongPressGestureRecognizer) {
        let at = cell(at: press.location(in: self))
        switch press.state {
        case .began:
            anchor = core.wordAt(at: at)
            canvas.selection = anchor
            UISelectionFeedbackGenerator().selectionChanged()
        case .changed:
            guard let anchor else { return }
            canvas.selection = if at.isBefore(anchor.from) {
                StretchView(from: at, to: anchor.to)
            } else if anchor.to.isBefore(at) {
                StretchView(from: anchor.from, to: SpotView(row: at.row, column: at.column + 1))
            } else {
                anchor
            }
        case .ended:
            guard let chosen = canvas.selection else { return }
            let text = core.text(from: chosen.from, to: chosen.to)
            guard !text.allSatisfy(\.isWhitespace) else { return canvas.selection = nil }
            UIPasteboard.general.string = text
            onCopy()
        default:
            canvas.selection = nil
        }
    }

    @objc private func tap() {
        canvas.selection = nil
        onTap()
    }
}

private extension SpotView {
    func isBefore(_ other: SpotView) -> Bool { (row, column) < (other.row, other.column) }
}

extension StretchView {
    /// The columns of a row that are in it.
    func columns(of row: UInt64, width: UInt16) -> Range<UInt16>? {
        guard (from.row...max(from.row, to.row)).contains(row) else { return nil }
        let first = row == from.row ? min(from.column, width) : 0
        let last = row == to.row ? min(to.column, width) : width
        return first < last ? first..<last : nil
    }
}

private extension TalkColors {
    static func now(_ traits: UITraitCollection) -> TalkColors {
        let hex = { (color: Color) -> UInt32 in
            var (red, green, blue, alpha) = (CGFloat(0), CGFloat(0), CGFloat(0), CGFloat(0))
            let color = UIColor(color).resolvedColor(with: traits)
            color.getRed(&red, green: &green, blue: &blue, alpha: &alpha)
            let part = { (part: CGFloat) in UInt32((min(max(part, 0), 1) * 255).rounded()) }
            return part(red) << 16 | part(green) << 8 | part(blue)
        }
        return TalkColors(
            ground: hex(Palette.card), body: hex(Palette.body), dim: hex(Palette.dim),
            red: hex(Palette.red), green: hex(Palette.green), yellow: hex(Palette.yellow),
            blue: hex(Palette.blue), mauve: hex(Palette.mauve), cyan: hex(Palette.cyan)
        )
    }
}

/// The rows that are in sight.
final class TerminalCanvas: UIView {
    weak var scroll: TerminalScroll?
    /// How far the first row is above it.
    var top: CGFloat = 0
    var selection: StretchView? { didSet { setNeedsDisplay() } }

    /// Pieces of text with the place where each begins.
    private struct Line {
        let runs: [TerminalRun]
        let texts: [(CGFloat, CTLine)]
    }

    private var lines: [UInt64: Line] = [:]
    private var start: UInt64 = 0
    private var columns: UInt16 = 1
    private var cursor: CursorView?
    private var cell: CGFloat
    private var row: CGFloat
    private var usual: UIFont
    private var bold: UIFont

    fileprivate init(grid: Grid) {
        (cell, row) = (grid.cell, grid.row)
        (usual, bold) = (Face.mono.terminal(grid.size), Face.monoBold.terminal(grid.size))
        super.init(frame: .zero)
        isOpaque = false
        contentMode = .redraw
        isAccessibilityElement = true
        accessibilityTraits = [.staticText, .updatesFrequently]
        accessibilityIdentifier = "terminal"
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("made in code") }

    /// The lines that are in sight, for those who hear them.
    override var accessibilityValue: String? {
        get {
            let rows = lines.keys.sorted().map { number in
                var text = ""
                var column = 0
                for run in lines[number]?.runs ?? [] {
                    text += String(repeating: " ", count: max(0, Int(run.column) - column)) + run.text
                    column = Int(run.column) + Int(run.columns)
                }
                return text
            }
            return rows.joined(separator: "\n").trimmingCharacters(in: .newlines)
        }
        set {}
    }

    fileprivate func set(_ grid: Grid) {
        (cell, row) = (grid.cell, grid.row)
        (usual, bold) = (Face.mono.terminal(grid.size), Face.monoBold.terminal(grid.size))
        lines = lines.mapValues { line(of: $0.runs) }
        setNeedsDisplay()
    }

    func take(_ picture: PictureView, count: UInt64) {
        (start, columns, cursor) = (picture.start, picture.columns, picture.cursor)
        // The terminal can have fewer rows than there is room for.
        let range = picture.first..<max(picture.first, min(picture.first + count, picture.end))
        lines = lines.filter { range.contains($0.key) }
        for row in picture.news { lines[row.number] = line(of: row.runs) }
        setNeedsDisplay()
    }

    private func line(of runs: [TerminalRun]) -> Line {
        var texts: [(CGFloat, CTLine)] = []
        for run in runs {
            let font = run.isBold ? bold : usual
            var attributes: [NSAttributedString.Key: Any] = [
                .font: font, .foregroundColor: UIColor(hex: run.ink, alpha: run.isDim ? 0.7 : 1),
                .ligature: 0,
            ]
            if run.isUnderlined { attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue }
            let add = { (text: String, column: CGFloat, width: CGFloat) in
                let line = CTLineCreateWithAttributedString(
                    NSAttributedString(string: text, attributes: attributes))
                let aside = width > 0
                    ? max(0, (width - CTLineGetTypographicBounds(line, nil, nil, nil)) / 2) : 0
                texts.append((column * self.cell + aside, line))
            }
            let first = CGFloat(run.column)
            if run.text.utf8.allSatisfy({ $0 < 0x80 }) {
                add(run.text, first, 0)
            } else if run.columns > 1, run.text.unicodeScalars.count == Int(run.columns) {
                // Another font can have characters of another width.
                for (at, scalar) in run.text.unicodeScalars.enumerated() where scalar != " " {
                    add(String(scalar), first + CGFloat(at), cell)
                }
            } else {
                add(run.text, first, CGFloat(run.columns) * cell)
            }
        }
        return Line(runs: runs, texts: texts)
    }

    override func draw(_ rect: CGRect) {
        guard let context = UIGraphicsGetCurrentContext() else { return }
        let inset = TerminalScroll.inset
        let y = { (number: UInt64) in
            CGFloat(number - min(number, self.start)) * self.row - self.top
        }
        let box = { (row: UInt64, column: UInt16, columns: UInt16) in
            CGRect(
                x: inset + CGFloat(column) * self.cell, y: y(row),
                width: CGFloat(columns) * self.cell, height: self.row
            )
        }
        for (number, line) in lines {
            for run in line.runs {
                guard let under = run.under else { continue }
                UIColor(hex: under, alpha: 1).setFill()
                context.fill(box(number, run.column, run.columns))
            }
            if let chosen = selection?.columns(of: number, width: columns) {
                UIColor(Palette.blue).withAlphaComponent(0.3).setFill()
                context.fill(box(number, chosen.lowerBound, chosen.upperBound - chosen.lowerBound))
            }
        }
        if let cursor {
            UIColor(Palette.ink).withAlphaComponent(0.35).setFill()
            context.fill(box(cursor.at.row, cursor.at.column, cursor.columns))
        }
        context.textMatrix = CGAffineTransform(scaleX: 1, y: -1)
        let baseline = (row - usual.ascender + usual.descender) / 2 + usual.ascender
        for (number, line) in lines {
            for (x, text) in line.texts {
                context.textPosition = CGPoint(x: inset + x, y: y(number) + baseline)
                CTLineDraw(text, context)
            }
        }
    }
}

private extension UIColor {
    convenience init(hex: UInt32, alpha: CGFloat) {
        let part = { (shift: UInt32) in CGFloat((hex >> shift) & 0xFF) / 255 }
        self.init(red: part(16), green: part(8), blue: part(0), alpha: alpha)
    }
}
