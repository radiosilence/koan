import KoanFFI
import SwiftUI

/// The cache as one bar: what was saved, what was cached to play and the
/// covers, against the limit when there is one, with a key beneath. Saved
/// files never go; cached ones go when the cache needs the room.
struct UsageBar: View {
    let usage: CacheUsage

    var body: some View {
        let used = usage.pinned + usage.fetched + usage.artwork
        // A limit of nothing is no cache, not a cache over its limit.
        let limit = usage.limit.flatMap { $0 > 0 ? $0 : nil }
        let whole = max(max(limit ?? used, used), 1)
        let parts: [(AnyShapeStyle, UInt64, String)] = [
            (KoanTheme.style(.ink, system: .primary), usage.pinned, "offlined"),
            (KoanTheme.style(.muted, system: .secondary), usage.fetched, "cached to play"),
            (KoanTheme.style(.accent, system: .tint), usage.artwork, "covers"),
        ]
        VStack(alignment: .leading, spacing: KoanTheme.Space.s) {
            Text(limit.map { "\(Format.bytes(Int64(used))) of \(Format.bytes(Int64($0)))" }
                ?? "\(Format.bytes(Int64(used))) on this device")
                .monospacedDigit()
            GeometryReader { geometry in
                HStack(spacing: 0) {
                    ForEach(Array(parts.enumerated()), id: \.offset) { _, part in
                        Rectangle()
                            .fill(part.0)
                            .frame(width: geometry.size.width * CGFloat(Double(part.1) / Double(whole)))
                    }
                    Spacer(minLength: 0)
                }
            }
            .frame(height: 6)
            .background(KoanTheme.style(.rule, system: .quaternary))
            HStack(spacing: KoanTheme.Space.m) {
                ForEach(Array(parts.enumerated()), id: \.offset) { _, part in
                    HStack(spacing: KoanTheme.Space.xs) {
                        Rectangle().fill(part.0).frame(width: 8, height: 8)
                        Text("\(part.2) \(Format.bytes(Int64(part.1)))")
                            .koanText(.fine, .muted)
                    }
                }
            }
        }
        .accessibilityElement(children: .combine)
    }
}
