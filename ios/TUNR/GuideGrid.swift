import SwiftUI

/// The guide's timeline: channels down the left, one day across. Only what is on
/// the screen exists, whatever the number of channels and programmes.
struct GuideTimeline: UIViewRepresentable {
    let channels: [Channel]
    /// Goes up with each other list, which starts at its top.
    let list: Int
    let programs: [Int: [GuideProgram]]
    /// The day shown, with the night after it, and the time, in milliseconds.
    let day: ClosedRange<Double>
    let now: Double
    let playing: Int?
    /// Goes up to come back to the present.
    let jump: Int
    let scrolled: Scrolled
    let top: CGFloat
    let bottom: CGFloat
    let wide: Bool
    let onChannel: (Channel) -> Void
    let onProgram: (Channel, GuideProgram) -> Void
    let onRows: (Int, Int) -> Void

    final class Coordinator { var list = 0, jump = 0 }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> GuideGrid {
        context.coordinator.list = list
        context.coordinator.jump = jump
        let grid = GuideGrid(column: wide ? 200 : 104)
        grid.contentInset.top = top
        grid.verticalScrollIndicatorInsets.top = top
        grid.contentOffset.y = -top
        scrolled.follow(grid)
        return grid
    }

    func updateUIView(_ grid: GuideGrid, context: Context) {
        grid.onChannel = onChannel
        grid.onProgram = onProgram
        grid.onRows = onRows
        grid.contentInset.bottom = bottom
        grid.verticalScrollIndicatorInsets.bottom = bottom
        grid.show(channels, programs, day: day, now: now, playing: playing)
        if context.coordinator.list != list {
            context.coordinator.list = list
            grid.setContentOffset(CGPoint(x: grid.contentOffset.x, y: -top), animated: false)
        }
        if context.coordinator.jump != jump {
            context.coordinator.jump = jump
            grid.goToNow(animated: Look.shared.motion != nil)
        }
    }
}

final class GuideGrid: UIScrollView {
    private static let row: CGFloat = 60
    private static let ruler: CGFloat = 34
    /// Points for a minute.
    private static let scale: CGFloat = 4.2

    var onChannel: (Channel) -> Void = { _ in }
    var onProgram: (Channel, GuideProgram) -> Void = { _, _ in }
    var onRows: (Int, Int) -> Void = { _, _ in }

    private let column: CGFloat
    private var channels: [Channel] = []
    private var programs: [Int: [GuideProgram]] = [:]
    private var day: ClosedRange<Double> = 0 ... 1
    private var now = 0.0
    private var playing: Int?
    private var opened = false
    private var rows = (-1, -1)

    private var blocks: [String: GuideBlock] = [:]
    private var spareBlocks: [GuideBlock] = []
    private var heads: [Int: GuideHead] = [:]
    private var spareHeads: [GuideHead] = []
    private var notes: [Int: UILabel] = [:]
    private var hours: [Int: UILabel] = [:]
    private let line = UIView()
    private let bar = UIView()
    private let times = UIView()
    private let clock = UILabel()

    init(column: CGFloat) {
        self.column = column
        super.init(frame: .zero)
        backgroundColor = UIColor(Color.ground)
        contentInsetAdjustmentBehavior = .never
        isDirectionalLockEnabled = true
        alwaysBounceVertical = true
        keyboardDismissMode = .onDrag
        line.backgroundColor = UIColor(Color.gold)
        line.isUserInteractionEnabled = false
        bar.backgroundColor = UIColor(Color.ground)
        times.clipsToBounds = true
        clock.font = .monospacedDigitSystemFont(ofSize: 11, weight: .semibold)
        clock.textAlignment = .center
        clock.textColor = Theme.current.light ? .white : .black
        clock.backgroundColor = UIColor(Color.gold)
        clock.layer.cornerRadius = 9
        clock.clipsToBounds = true
        // From the back: programmes, the present, channels, hours.
        addSubview(line)
        addSubview(bar)
        bar.addSubview(times)
        times.addSubview(clock)
    }

    required init?(coder: NSCoder) { fatalError("made in code only") }

    /// A finger that moves scrolls, also when it began on a programme.
    override func touchesShouldCancel(in view: UIView) -> Bool { true }

    private func x(_ ms: Double) -> CGFloat { CGFloat((ms - day.lowerBound) / 60_000) * Self.scale }

    func show(_ channels: [Channel], _ programs: [Int: [GuideProgram]], day: ClosedRange<Double>, now: Double, playing: Int?) {
        self.channels = channels
        self.programs = programs
        self.day = day
        self.now = now
        self.playing = playing
        let size = CGSize(width: column + x(day.upperBound), height: Self.ruler + CGFloat(channels.count) * Self.row)
        if contentSize != size { contentSize = size }
        // Drawn again with what is known now.
        for (_, b) in blocks { putAway(b) }
        blocks = [:]
        for (_, h) in heads { putAway(h) }
        heads = [:]
        for (_, l) in hours { l.removeFromSuperview() }
        hours = [:]
        setNeedsLayout()
    }

    func goToNow(animated: Bool) {
        let to = min(max(0, x(now) - 30 * Self.scale), max(0, contentSize.width - bounds.width))
        setContentOffset(CGPoint(x: to, y: contentOffset.y), animated: animated)
    }

    private func putAway(_ b: GuideBlock) {
        b.isHidden = true
        spareBlocks.append(b)
    }

    private func putAway(_ h: GuideHead) {
        h.isHidden = true
        spareHeads.append(h)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.width > column else { return }
        if !opened {
            opened = true
            goToNow(animated: false)
        }
        // The hours stay at the top once what is above them has gone.
        let left = contentOffset.x, top = max(0, contentOffset.y)
        let first = max(0, Int(top / Self.row))
        let last = min(channels.count - 1, Int((top + bounds.height - Self.ruler) / Self.row))
        layoutRuler(left, top)
        line.isHidden = !day.contains(now)
        line.frame = CGRect(x: column + x(now) - 1, y: top + Self.ruler, width: 2, height: bounds.height)
        var usedBlocks = Set<String>(), usedRows = Set<Int>()
        if first <= last {
            for i in first ... last {
                let c = channels[i]
                let y = Self.ruler + CGFloat(i) * Self.row
                usedRows.insert(c.id)
                head(c).frame = CGRect(x: left, y: y, width: column, height: Self.row)
                let all = programs[c.id]
                note(c.id, empty: all?.isEmpty == true).frame = CGRect(x: left + column + 14, y: y, width: 200, height: Self.row)
                for p in all ?? [] {
                    let from = column + x(max(p.startMs, day.lowerBound)), to = column + x(min(p.endMs, day.upperBound))
                    guard to > left + column, from < left + bounds.width, to - from > 3 else { continue }
                    let key = "\(c.id) \(p.id)"
                    usedBlocks.insert(key)
                    let b = block(key, c, p)
                    b.frame = CGRect(x: from + 1, y: y + 3, width: to - from - 3, height: Self.row - 6)
                    // Its title stays in sight while its start is not.
                    b.inset = min(max(0, left + column - from), max(0, to - from - 60))
                }
            }
        }
        for (key, b) in blocks where !usedBlocks.contains(key) {
            putAway(b)
            blocks[key] = nil
        }
        for (id, h) in heads where !usedRows.contains(id) {
            putAway(h)
            heads[id] = nil
        }
        for (id, n) in notes where !usedRows.contains(id) {
            n.removeFromSuperview()
            notes[id] = nil
        }
        if first <= last, rows != (first, last) {
            rows = (first, last)
            // Not while the page is being drawn.
            DispatchQueue.main.async { [weak self] in self?.onRows(first, last) }
        }
    }

    private func layoutRuler(_ left: CGFloat, _ top: CGFloat) {
        bar.frame = CGRect(x: left, y: top, width: bounds.width, height: Self.ruler)
        times.frame = CGRect(x: column, y: 0, width: bounds.width - column, height: Self.ruler)
        let step = 30 * Self.scale
        let first = max(0, Int(left / step)), last = max(first, min(Int(x(day.upperBound) / step), Int((left + bounds.width - column) / step)))
        for s in first ... last {
            let label = hours[s] ?? {
                let l = UILabel()
                l.font = .monospacedDigitSystemFont(ofSize: 12, weight: s % 2 == 0 ? .semibold : .regular)
                l.textColor = s % 2 == 0 ? .label : .secondaryLabel
                l.text = clockText(day.lowerBound + Double(s) * 1_800_000)
                times.insertSubview(l, belowSubview: clock)
                hours[s] = l
                return l
            }()
            label.frame = CGRect(x: CGFloat(s) * step - left + 6, y: 0, width: step - 8, height: Self.ruler)
        }
        for (s, l) in hours where s < first || s > last {
            l.removeFromSuperview()
            hours[s] = nil
        }
        clock.isHidden = !day.contains(now)
        clock.text = clockText(now)
        let width = clock.intrinsicContentSize.width + 14
        clock.frame = CGRect(x: x(now) - left - width / 2, y: 8, width: width, height: 18)
        // An hour half under the clock would only be in its way.
        for l in hours.values { l.isHidden = !clock.isHidden && CGRect(origin: l.frame.origin, size: l.intrinsicContentSize).intersects(CGRect(x: clock.frame.minX - 4, y: 0, width: width + 8, height: Self.ruler)) }
    }

    private func block(_ key: String, _ c: Channel, _ p: GuideProgram) -> GuideBlock {
        if let b = blocks[key] { return b }
        let b = spareBlocks.popLast() ?? {
            let new = GuideBlock()
            new.addAction(UIAction { [weak self, weak new] _ in
                if let new, let c = new.channel, let p = new.program { self?.onProgram(c, p) }
            }, for: .touchUpInside)
            insertSubview(new, belowSubview: line)
            return new
        }()
        b.show(c, p, now: now)
        b.isHidden = false
        blocks[key] = b
        return b
    }

    private func head(_ c: Channel) -> GuideHead {
        if let h = heads[c.id] { return h }
        let h = spareHeads.popLast() ?? {
            let new = GuideHead(wide: column > 150)
            new.addAction(UIAction { [weak self, weak new] _ in
                if let c = new?.channel { self?.onChannel(c) }
            }, for: .touchUpInside)
            insertSubview(new, belowSubview: bar)
            return new
        }()
        h.show(c, playing: playing == c.id)
        h.isHidden = false
        heads[c.id] = h
        return h
    }

    private func note(_ id: Int, empty: Bool) -> UILabel {
        let n = notes[id] ?? {
            let new = UILabel()
            new.font = .systemFont(ofSize: 12)
            new.textColor = .secondaryLabel
            new.text = "No guide data"
            insertSubview(new, belowSubview: line)
            notes[id] = new
            return new
        }()
        n.isHidden = !empty
        return n
    }
}

/// One programme.
private final class GuideBlock: UIControl {
    private let title = UILabel()
    private let time = UILabel()
    private(set) var channel: Channel?
    private(set) var program: GuideProgram?
    var inset: CGFloat = 0 { didSet { if inset != oldValue { setNeedsLayout() } } }
    override var isHighlighted: Bool { didSet { alpha = isHighlighted ? 0.6 : 1 } }

    init() {
        super.init(frame: .zero)
        layer.cornerRadius = 11
        layer.cornerCurve = .continuous
        clipsToBounds = true
        title.font = .systemFont(ofSize: 13, weight: .semibold)
        time.font = .monospacedDigitSystemFont(ofSize: 11, weight: .regular)
        addSubview(title)
        addSubview(time)
        isAccessibilityElement = true
        accessibilityTraits = .button
    }

    required init?(coder: NSCoder) { fatalError("made in code only") }

    func show(_ c: Channel, _ p: GuideProgram, now: Double) {
        channel = c
        program = p
        alpha = 1
        let on = p.startMs <= now && p.endMs > now, over = p.endMs <= now
        title.text = p.title
        time.text = "\(clockText(p.startMs)) – \(clockText(p.endMs))" + (over && p.catchup ? " · Replay" : "")
        backgroundColor = on ? UIColor(Color.gold).withAlphaComponent(0.2) : UIColor.label.withAlphaComponent(over ? 0.035 : 0.075)
        title.textColor = over && !p.catchup ? .secondaryLabel : .label
        time.textColor = on ? UIColor(Color.gold) : .secondaryLabel
        accessibilityLabel = "\(p.title), \(c.name), \(time.text ?? "")"
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let x = inset + 10, width = max(0, bounds.width - inset - 16)
        title.frame = CGRect(x: x, y: 9, width: width, height: 18)
        time.frame = CGRect(x: x, y: 28, width: width, height: 15)
    }
}

/// One channel, at the left of its programmes.
private final class GuideHead: UIControl {
    private let wide: Bool
    private let logo = UIImageView()
    private let name = UILabel()
    private let mark = UIView()
    private var reading: Task<Void, Never>?
    private(set) var channel: Channel?
    override var isHighlighted: Bool { didSet { name.alpha = isHighlighted ? 0.5 : 1 } }

    init(wide: Bool) {
        self.wide = wide
        super.init(frame: .zero)
        backgroundColor = UIColor(Color.ground)
        logo.contentMode = .scaleAspectFit
        name.font = .systemFont(ofSize: wide ? 13 : 11, weight: .medium)
        name.numberOfLines = 2
        name.textAlignment = wide ? .natural : .center
        mark.backgroundColor = UIColor(Color.gold)
        mark.layer.cornerRadius = 1.5
        [logo, name, mark].forEach(addSubview)
        isAccessibilityElement = true
        accessibilityTraits = .button
    }

    required init?(coder: NSCoder) { fatalError("made in code only") }

    func show(_ c: Channel, playing: Bool) {
        let other = channel?.logo != c.logo
        channel = c
        name.text = c.name
        name.textColor = playing ? UIColor(Color.gold) : .label
        mark.isHidden = !playing
        accessibilityLabel = "Watch \(c.name)"
        if other {
            reading?.cancel()
            logo.image = nil
            if let url = c.logo, !url.isEmpty {
                reading = Task { [weak self] in
                    let image = await Artwork.read(url, width: 44)
                    guard !Task.isCancelled else { return }
                    self?.logo.image = image
                    self?.setNeedsLayout()
                }
            }
        }
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let has = logo.image != nil
        mark.frame = CGRect(x: 2, y: 12, width: 3, height: bounds.height - 24)
        if wide {
            logo.frame = CGRect(x: 16, y: 14, width: 44, height: bounds.height - 28)
            name.frame = CGRect(x: has ? 70 : 16, y: 4, width: bounds.width - (has ? 78 : 24), height: bounds.height - 8)
        } else {
            logo.frame = CGRect(x: 10, y: 7, width: bounds.width - 20, height: 26)
            name.numberOfLines = has ? 1 : 2
            name.frame = has ? CGRect(x: 8, y: 36, width: bounds.width - 14, height: 16) : CGRect(x: 8, y: 4, width: bounds.width - 14, height: bounds.height - 8)
        }
    }
}

private let clockFormat: DateFormatter = {
    let f = DateFormatter()
    f.dateStyle = .none
    f.timeStyle = .short
    return f
}()

/// The time of day, as this device writes it.
func clockText(_ ms: Double) -> String { clockFormat.string(from: Date(timeIntervalSince1970: ms / 1000)) }
