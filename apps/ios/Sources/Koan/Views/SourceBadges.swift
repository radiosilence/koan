import KoanFFI
import SwiftUI

/// Where a track's bytes are, in one mark.
///
/// A cloud that fills as the track comes down: empty means the server has it
/// and this machine does not, a ring means it is arriving, filled means it is
/// here. One slot rather than two, and the progress lives in it rather than
/// beside it — the eye already goes to this column to ask "have I got this?",
/// and a transfer is the same question mid-answer.
///
/// A saved track draws a disk in the cloud's place: solid once it is here,
/// empty while it is on its way, dotted while it is owed and the server is out
/// of reach. Saving is the person's intent; the fill is whether the file came.
///
/// A local file is not a cloud at all and keeps its own mark. A row that is
/// both — local files that also exist on the server — reads as downloaded,
/// which is what it is.
///
/// Shared by every view that lists tracks so the vocabulary is the same
/// wherever you meet it.
struct SourceBadges: View {
    let onServer: Bool
    let onDisk: Bool
    /// The library track, when the row has one: what says whether it is saved.
    var trackId: Int64?
    /// The track whose transfer this row is waiting on, when it is waiting on
    /// one.
    ///
    /// An id rather than a figure, deliberately. The figure moves at the
    /// display's rate while the transfer runs, and `TransferMeter` hands it to
    /// the ring's layer; no view body reads it.
    var transferring: Int64?

    @Environment(TransferMeter.self) private var meter
    @Environment(LibraryModel.self) private var library
    @Environment(EngineMirror.self) private var mirror

    var body: some View {
        Group {
            if let transferring {
                TransferRing(transfer: transferring, meter: meter)
            } else if onServer, let trackId, library.isSaved(track: trackId) {
                if onDisk {
                    KoanIcon(Icon.saved)
                        .foregroundStyle(KoanTheme.style(.ink, system: .primary))
                        .help("Offlined to this device")
                } else if mirror.connection?.outOfReach == true {
                    KoanIcon(Icon.savedAway)
                        .foregroundStyle(KoanTheme.style(.muted, system: .tertiary))
                        .help("Offlined, waiting for the server")
                } else {
                    KoanIcon(Icon.savedPending)
                        .foregroundStyle(KoanTheme.style(.muted, system: .secondary))
                        .help("Offlined, on its way")
                }
            } else if onServer {
                // Visible enough to be read at a glance down a list.
                KoanIcon(onDisk ? Icon.cloudKept : Icon.cloud)
                    .foregroundStyle(onDisk ? KoanTheme.style(.muted, system: .secondary) : KoanTheme.style(.muted, system: .tertiary))
                    .help(onDisk ? "Cached to play" : "On your server, downloads on play")
            } else if onDisk {
                KoanIcon(Icon.onDevice)
                    .foregroundStyle(KoanTheme.style(.muted, system: .secondary))
                    .help("Local file")
            }
        }
        .font(.system(size: 11))
        // Fixed, so a row does not shift as the mark changes under it — every
        // state has to occupy the same space as every other.
        .frame(width: 14, height: 14)
    }
}

/// The ring a transfer draws, fed by `TransferMeter` as layer geometry.
private struct TransferRing: UIViewRepresentable {
    let transfer: Int64
    let meter: TransferMeter

    func makeUIView(context: Context) -> TransferRingView { TransferRingView() }

    func updateUIView(_ view: TransferRingView, context: Context) {
        view.meter = meter
        meter.follow(view, transfer: transfer)
    }

    static func dismantleUIView(_ view: TransferRingView, coordinator: ()) {
        view.meter?.follow(view, transfer: nil)
    }
}

/// A ring that fills as the bytes land. A transfer whose length the server
/// never gave has no fraction to show and spins.
final class TransferRingView: LayerView, TransferGauge {
    private let ring = CAShapeLayer()
    weak var meter: TransferMeter?

    override init(frame: CGRect) {
        super.init(frame: frame)
        ring.fillColor = nil
        ring.lineWidth = 1.5
        ring.lineCap = .round
        ring.strokeEnd = 0.7
        ring.actions = ["strokeEnd": NSNull(), "path": NSNull(), "bounds": NSNull(), "position": NSNull()]
        layer.addSublayer(ring)
        appearanceChanged()
        spin()
        say("Downloading")
    }

    func take(_ figure: TransferFigure) {
        say(figure.progress.map { "Downloading — \(Int($0 * 100))%" } ?? "Downloading")
        guard let fraction = figure.progress else { return spin() }
        ring.removeAnimation(forKey: "spin")
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        ring.strokeEnd = max(0.02, fraction)
        CATransaction.commit()
    }

    private func spin() {
        guard ring.animation(forKey: "spin") == nil else { return }
        ring.strokeEnd = 0.7
        let spin = CABasicAnimation(keyPath: "transform.rotation.z")
        spin.toValue = Double.pi * 2
        spin.duration = 1
        spin.repeatCount = .infinity
        ring.add(spin, forKey: "spin")
    }

    override func layoutLayers() {
        let side = min(bounds.width, bounds.height, 12)
        ring.frame = CGRect(x: (bounds.width - side) / 2, y: (bounds.height - side) / 2, width: side, height: side)
        ring.path = CGPath(ellipseIn: ring.bounds.insetBy(dx: 1, dy: 1), transform: nil)
    }

    override func appearanceChanged() { ring.strokeColor = resolved(.secondaryLabel) }

    /// The tooltip, set here rather than with `.help` so a percentage
    /// changing never runs a body. A phone has no hover and nothing to set.
    private func say(_ text: String) {
    }
}

extension SourceBadges {
    /// A library row, plus whatever the queue knows about fetching it. The
    /// queue is the only thing that knows a transfer is running; the library
    /// row only ever learns it finished.
    init(track: Track, queued: QueueItem? = nil) {
        self.init(
            onServer: track.onServer,
            onDisk: track.onDisk,
            trackId: track.id,
            transferring: SourceBadges.transfer(of: queued)
        )
    }

    /// The transfer a queue item is waiting on, if its status says it is —
    /// named by its track, since a track queued twice is fetched once.
    nonisolated static func transfer(of item: QueueItem?) -> Int64? {
        guard let item, item.status == .downloading else { return nil }
        return item.trackId
    }
}
