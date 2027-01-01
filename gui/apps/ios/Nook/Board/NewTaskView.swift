import SwiftUI

/// Whether a sheet is still there, for an answer that comes late.
@MainActor
private final class Presence {
    var isOpen = true
}

struct NewTaskView: View {
    @Environment(\.dismiss) private var dismiss
    @Bindable var computer: OpenComputer

    @State private var project = ""
    @State private var presence = Presence()
    @State private var agents: [String] = []
    @State private var agent: String?
    @State private var issue: IssueView?
    @State private var urgency = Urgency.normal
    @State private var scope = ""
    @State private var hasMore = false
    @State private var findsIssue = false
    @State private var isStarting = false
    @State private var problem: String?

    private var projects: [(name: String, label: String)] {
        computer.board.places.compactMap { place in
            guard case .project(let name) = place.place else { return nil }
            return (name, place.name)
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            SheetHead(title: "New task") { dismiss() }
                .padding(.horizontal, 20)
                .padding(.top, 16)
                .padding(.bottom, 8)
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    field("Project") {
                        choice(projects.first { $0.name == project }?.label ?? "None") {
                            Picker("Project", selection: $project) {
                                ForEach(projects, id: \.name) { Text($0.label).tag($0.name) }
                            }
                        }
                    }
                    what
                    field("Agent") {
                        choice(agent ?? agents.first ?? "Default") {
                            Picker("Agent", selection: $agent) {
                                ForEach(Array(agents.enumerated()), id: \.element) { at, name in
                                    Text(name).tag(at == 0 ? nil : name as String?)
                                }
                            }
                        }
                    }
                    DisclosureGroup(isExpanded: $hasMore) { advanced } label: {
                        Text("Advanced").face(.medium, 15).foregroundStyle(Palette.muted)
                    }
                    if let problem { Notice(text: problem, tone: .stopped) }
                }
                .padding(20)
            }
            HStack(spacing: 10) {
                Button("Cancel") { dismiss() }.buttonStyle(WideButton())
                Button(isStarting ? "Starting" : "Start", action: start)
                    .buttonStyle(WideButton(weight: .strong))
                    .disabled(isStarting || project.isEmpty)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
        }
        .background(Palette.background)
        .interactiveDismissDisabled(!computer.newText.isEmpty)
        .onAppear {
            if case .project(let name) = computer.board.place { project = name }
            if project.isEmpty { project = projects.first?.name ?? "" }
        }
        .onDisappear { presence.isOpen = false }
        .task(id: project) { await readAgents() }
        .sheet(isPresented: $findsIssue) {
            IssuesView(computer: computer, project: project) { issue = $0 }
        }
    }

    private var what: some View {
        VStack(alignment: .leading, spacing: 6) {
            Flow(gap: 12) {
                Text("What should the agent do?").face(.regular, 14).foregroundStyle(Palette.muted)
                Button("From a GitHub issue") { findsIssue = true }
                    .face(.medium, 14)
                    .foregroundStyle(Palette.ink)
                    .disabled(project.isEmpty)
            }
            if let issue {
                HStack {
                    Text(verbatim: "#\(issue.number) \(issue.title)")
                        .face(.medium, 15)
                        .foregroundStyle(Palette.ink)
                    Spacer()
                    SquareButton(symbol: "xmark", label: "Without the issue") { self.issue = nil }
                }
                .padding(.leading, 12)
                .background(Palette.surface, in: .rect(cornerRadius: 9))
            }
            WritingField(prompt: issue == nil ? "Describe the task" : "Say more, if the issue is not enough",
                         text: $computer.newText, lines: 5)
        }
    }

    private var advanced: some View {
        VStack(alignment: .leading, spacing: 16) {
            Picker("Priority", selection: $urgency) {
                Text("Low").tag(Urgency.low)
                Text("Normal").tag(Urgency.normal)
                Text("Urgent").tag(Urgency.urgent)
            }
            .pickerStyle(.segmented)
            field("Files that the agent may change") {
                WritingField(prompt: "src/** docs/**", text: $scope, isMono: true, isOneLine: true)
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
        guard !project.isEmpty else { return }
        agent = nil
        issue = nil
        problem = nil
        let (core, project) = (computer.core, project)
        do {
            let found = try await offMain { try core.agents(project: project) }
            // Of another project, if the person has chosen one since.
            if !Task.isCancelled { agents = found }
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
        // The issue alone can say all that there is to do.
        let text = computer.newText
        let said = text.isEmpty ? issue.map { "Resolve issue #\($0.number)." } ?? "" : text
        let new = TaskToStart(
            project: project, text: said, agent: agent, issue: issue?.number,
            urgency: urgency, scope: scope
        )
        let (core, computer, presence) = (computer.core, computer, presence)
        Task {
            do {
                let started = try await offMain { try core.startTask(new: new) }
                computer.toast = started.says
                // The next one can be written already.
                if computer.newText == text { computer.newText = "" }
                if presence.isOpen { dismiss() }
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
            SheetHead(title: "Open issues") { dismiss() }
            WritingField(prompt: "Find an issue", text: $search, isOneLine: true)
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
