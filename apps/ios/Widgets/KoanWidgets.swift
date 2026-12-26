import ActivityKit
import AppIntents
import SwiftUI
import WidgetKit

/// The widget extension: what iOS draws for kōan outside the app — the Live
/// Activity for another device this phone is controlling, or the renderer it
/// is playing to.
@main
struct KoanWidgets: WidgetBundle {
    var body: some Widget {
        RemoteActivityWidget()
    }
}

struct RemoteActivityWidget: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: RemoteActivity.self) { context in
            LockScreen(state: context.state, on: context.attributes, stale: context.isStale)
                .padding(16)
                .activityBackgroundTint(nil)
        } dynamicIsland: { context in
            let state = context.state
            let on = context.attributes
            return DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    Sleeve(art: state.art, side: 44)
                }
                DynamicIslandExpandedRegion(.center) {
                    VStack(alignment: .leading, spacing: 2) {
                        Label(state.device, systemImage: on.symbol)
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                        Titles(state: state)
                    }
                }
                DynamicIslandExpandedRegion(.bottom) {
                    if context.isStale {
                        Stale()
                    } else {
                        VStack(spacing: 8) {
                            Progress(state: state)
                            HStack {
                                Buttons(state: state, on: on)
                                if let volume = state.volume {
                                    Spacer()
                                    Volume(volume: volume)
                                }
                            }
                        }
                    }
                }
            } compactLeading: {
                Sleeve(art: state.art, side: 22, placeholder: on.symbol)
            } compactTrailing: {
                Image(systemName: state.playing ? "waveform" : "pause.fill")
            } minimal: {
                Image(systemName: state.playing ? "waveform" : "pause.fill")
            }
        }
    }
}

private extension RemoteActivity {
    var symbol: String {
        isRenderer == true ? "hifispeaker" : "laptopcomputer.and.iphone"
    }
}

private struct LockScreen: View {
    let state: RemoteActivity.ContentState
    let on: RemoteActivity
    let stale: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Label("Playing on \(state.device)", systemImage: on.symbol)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                if let volume = state.volume, !stale {
                    Spacer()
                    Volume(volume: volume)
                }
            }
            HStack(alignment: .center, spacing: 12) {
                Sleeve(art: state.art, side: 48)
                Titles(state: state)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if !stale {
                    Buttons(state: state, on: on)
                }
            }
            if stale {
                Stale()
            } else {
                Progress(state: state)
            }
        }
    }
}

/// The app went without ending the activity, so nothing here is known.
private struct Stale: View {
    var body: some View {
        Text("Open kōan to carry on")
            .font(.caption)
            .foregroundStyle(.secondary)
    }
}

/// The record's sleeve as the state carries it, or a quiet stand-in.
private struct Sleeve: View {
    let art: Data?
    let side: CGFloat
    var placeholder = "music.note"

    var body: some View {
        Group {
            if let art, let image = UIImage(data: art) {
                Image(uiImage: image)
                    .resizable()
                    .aspectRatio(contentMode: .fill)
            } else {
                Image(systemName: placeholder)
                    .font(.system(size: side * 0.45))
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(.quaternary)
            }
        }
        .frame(width: side, height: side)
        .clipShape(RoundedRectangle(cornerRadius: side * 0.18))
    }
}

private struct Titles: View {
    let state: RemoteActivity.ContentState

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(state.title ?? "Nothing playing")
                .font(.headline)
                .lineLimit(1)
            if let artist = state.artist {
                Text(artist)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
        }
    }
}

/// Runs on from where the device last said it was: iOS draws the moving bar,
/// so an update is needed only when the device does something.
private struct Progress: View {
    let state: RemoteActivity.ContentState

    var body: some View {
        if state.durationMs > 0 {
            if state.playing, state.ends > .now {
                ProgressView(timerInterval: state.started...state.ends, countsDown: false) {
                    EmptyView()
                } currentValueLabel: {
                    EmptyView()
                }
            } else {
                ProgressView(value: Double(state.positionMs), total: Double(state.durationMs))
            }
        }
    }
}

private struct Buttons: View {
    let state: RemoteActivity.ContentState
    let on: RemoteActivity

    var body: some View {
        HStack(spacing: 18) {
            button(.previous, "backward.fill")
            button(state.playing ? .pause : .resume, state.playing ? "pause.fill" : "play.fill")
                .font(.title2)
            button(.next, "forward.fill")
        }
        .buttonStyle(.plain)
        .font(.title3)
    }

    @ViewBuilder
    private func button(_ action: RemoteAction, _ symbol: String) -> some View {
        if on.isRenderer == true {
            Button(intent: RendererControlIntent(action: action)) { Image(systemName: symbol) }
        } else {
            Button(intent: RemoteControlIntent(device: on.deviceId, action: action)) {
                Image(systemName: symbol)
            }
        }
    }
}

/// The renderer's volume, in steps: a Live Activity has no sliders.
private struct Volume: View {
    let volume: UInt8

    var body: some View {
        HStack(spacing: 10) {
            Button(intent: RendererControlIntent(action: .quieter)) {
                Label("Volume down", systemImage: "speaker.minus.fill")
            }
            .disabled(volume == 0)
            Text(volume, format: .number)
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
                .frame(minWidth: 24)
                .accessibilityLabel("Volume \(volume)")
            Button(intent: RendererControlIntent(action: .louder)) {
                Label("Volume up", systemImage: "speaker.plus.fill")
            }
            .disabled(volume >= 100)
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.plain)
        .font(.body)
    }
}
