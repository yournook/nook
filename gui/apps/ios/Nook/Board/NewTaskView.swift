import SwiftUI

/// Whether a sheet is still there, for an answer that comes late.
@MainActor
private final class Presence {
    var isOpen = true
    /// The task to open once the sheet has gone.
    var found: Started?
}

struct NewTaskView: View {
    @Environment(\.dismiss) private var dismiss
    @Bindable var computer: OpenComputer

    @State private var presence = Presence()
    @State private var agents: [String] = []
    @State private var hasMore = false
    @State private var findsIssue = false
    @State private var isStarting = false
    @State private var problem: String?

    private var new: TaskToStart { computer.newTask }

    private var projects: [(name: String, label: String)] {
        computer.board.places.compactMap { place in
            guard case .project(let name) = place.place else { return nil }
            return (name, place.name)
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            SheetHead(title: say("New task")) { dismiss() }
                .padding(.horizontal, 20)
                .padding(.top, 16)
                .padding(.bottom, 8)
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    field(say("Project")) {
                        choice(projects.first { $0.name == new.project }?.label ?? say("None")) {
                            Picker(say("Project"), selection: $computer.newTask.project) {
                                ForEach(projects, id: \.name) { Text($0.label).tag($0.name) }
                            }
                        }
                    }
                    what
                    field(say("Agent")) {
                        choice(new.agent ?? agents.first ?? say("Default")) {
                            Picker(say("Agent"), selection: $computer.newTask.agent) {
                                ForEach(Array(agents.enumerated()), id: \.element) { at, name in
                                    Text(name).tag(at == 0 ? nil : name as String?)
                                }
                            }
                        }
                    }
                    DisclosureGroup(isExpanded: $hasMore) { advanced } label: {
                        Text(say("Advanced")).face(.medium, 15).foregroundStyle(Palette.muted)
                    }
                }
                .padding(20)
            }
            if let problem {
                Notice(text: problem, tone: .stopped).padding(.horizontal, 20).padding(.top, 12)
            }
            HStack(spacing: 10) {
                Button(say("Cancel")) { dismiss() }.buttonStyle(WideButton())
                Button(isStarting ? say("Starting") : say("Start"), action: start)
                    .buttonStyle(WideButton(weight: .strong))
                    .disabled(isStarting || new.project.isEmpty)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
        }
        .background(Palette.background)
        .interactiveDismissDisabled(!new.isBlank)
        .onAppear {
            // What was written stays with its project.
            if new.isBlank {
                computer.newTask = .blank
                if case .project(let name) = computer.board.place { computer.newTask.project = name }
            }
            if !projects.contains(where: { $0.name == new.project }) {
                computer.newTask.project = projects.first?.name ?? ""
            }
            hasMore = !new.scope.isEmpty || new.urgency != .normal
        }
        .onDisappear {
            presence.isOpen = false
            if let found = presence.found { computer.openTask(found.project, found.number) }
        }
        .onChange(of: new.project) {
            // They are of the other project.
            computer.newTask.agent = nil
            computer.newTask.issue = nil
        }
        .task(id: new.project) { await readAgents() }
        .sheet(isPresented: $findsIssue) {
            IssuesView(computer: computer, project: new.project) { computer.newTask.issue = $0 }
        }
    }

    private var what: some View {
        VStack(alignment: .leading, spacing: 6) {
            Flow(gap: 12) {
                Text(say("What should the agent do?")).face(.regular, 14).foregroundStyle(Palette.muted)
                Button(say("From a GitHub issue")) { findsIssue = true }
                    .face(.medium, 14)
                    .foregroundStyle(Palette.ink)
                    .disabled(new.project.isEmpty)
            }
            if let issue = new.issue {
                HStack {
                    Text(verbatim: "#\(issue.number) \(issue.title)")
                        .face(.medium, 15)
                        .foregroundStyle(Palette.ink)
                    Spacer()
                    SquareButton(symbol: "xmark", label: say("Without the issue")) {
                        computer.newTask.issue = nil
                    }
                }
                .padding(.leading, 12)
                .background(Palette.surface, in: .rect(cornerRadius: 9))
            }
            WritingField(
                prompt: new.issue == nil ? say("Describe the task") : say("Say more, if the issue is not enough"),
                name: say("What should the agent do?"), text: $computer.newTask.text, lines: 5
            )
        }
    }

    private var advanced: some View {
        VStack(alignment: .leading, spacing: 16) {
            Picker(say("Priority"), selection: $computer.newTask.urgency) {
                Text(say("Low")).tag(Urgency.low)
                Text(say("Normal")).tag(Urgency.normal)
                Text(say("Urgent")).tag(Urgency.urgent)
            }
            .pickerStyle(.segmented)
            field(say("Files that the agent may change")) {
                WritingField(
                    prompt: "src/** docs/**", name: say("Files that the agent may change"),
                    text: $computer.newTask.scope, isMono: true, isOneLine: true
                )
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            }
        }
        .padding(.top, 12)
    }

    private func field(_ name: String, @ViewBuilder content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(name).face(.regular, 14).foregroundStyle(Palette.muted)
            content()
        }
    }

    private func choice(_ chosen: String, @ViewBuilder options: () -> some View) -> some View {
        Menu(content: options) {
            HStack {
                Text(chosen).face(.regular, 16).foregroundStyle(Palette.ink)
                Spacer()
                Image(systemName: "chevron.down")
                    .font(.system(size: 11, weight: .bold))
                    .foregroundStyle(Palette.muted)
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 44)
            .background(Palette.card, in: .rect(cornerRadius: 9))
        }
    }

    private func readAgents() async {
        guard !new.project.isEmpty else { return }
        problem = nil
        let (core, project) = (computer.core, new.project)
        do {
            let found = try await offMain { try core.agents(project: project) }
            // Of another project, if the person has chosen one since.
            guard !Task.isCancelled else { return }
            agents = found
            if let agent = new.agent, !found.contains(agent) { computer.newTask.agent = nil }
        } catch {
            guard !Task.isCancelled else { return }
            agents = []
            problem = error.says
        }
    }

    private func start() {
        guard !isStarting else { return }
        isStarting = true
        problem = nil
        let (core, computer, presence, new) = (computer.core, computer, presence, new)
        Task {
            do {
                let started = try await offMain { try core.startTask(new: new) }
                computer.toast = started.says
                // The next one can be written already.
                if computer.newTask == new { computer.newTask = .blank }
                if presence.isOpen {
                    if started.opens { presence.found = started }
                    dismiss()
                }
            } catch {
                if presence.isOpen { problem = error.says } else { computer.failed(error.says) }
            }
            isStarting = false
        }
    }
}

private struct IssuesView: View {
    @Environment(\.dismiss) private var dismiss
    let computer: OpenComputer
    let project: String
    let onChoice: (IssueView) -> Void
    @State private var issues: [IssueView]?
    @State private var problem: String?
    @State private var search = ""

    private var found: [IssueView] {
        let words = search.split(separator: " ")
        return (issues ?? []).filter { issue in
            let text = "#\(issue.number) \(issue.title)"
            return words.allSatisfy { text.localizedStandardContains($0) }
        }
    }

    var body: some View {
        VStack(spacing: 12) {
            SheetHead(title: say("Open issues")) { dismiss() }
            WritingField(prompt: say("Find an issue"), text: $search, isOneLine: true)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 8) {
                    if let problem { Notice(text: problem, tone: .stopped) }
                    if issues == nil && problem == nil {
                        ProgressView().frame(maxWidth: .infinity).padding(40)
                    }
                    ForEach(found, id: \.number) { issue in
                        Button {
                            onChoice(issue)
                            dismiss()
                        } label: {
                            Text(verbatim: "#\(issue.number) \(issue.title)")
                                .face(.regular, 15)
                                .foregroundStyle(Palette.ink)
                                .multilineTextAlignment(.leading)
                                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                                .padding(.horizontal, 12)
                                .background(Palette.card, in: .rect(cornerRadius: 9))
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
        .padding(20)
        .background(Palette.background)
        .task {
            let (core, project) = (computer.core, project)
            do {
                issues = try await offMain { try core.issues(project: project) }
            } catch {
                problem = error.says
            }
        }
    }
}
