import Observation
import SwiftUI

/// An action from the button to its end: what is asked first, and what was said then.
@MainActor @Observable
final class Acting {
    struct Asked: Identifiable {
        let id = UUID()
        let action: Action
        let question: QuestionView
    }

    var asked: Asked?
    /// The button that waits for the computer.
    private(set) var busy: Action?

    func begin(_ action: Action, of task: TaskModel, in computer: OpenComputer) {
        guard busy == nil else { return }
        busy = action
        Task {
            do {
                asked = Asked(action: action, question: try await task.ask(action))
            } catch {
                computer.toast = error.says
            }
            busy = nil
        }
    }
}

extension View {
    func taskQuestions(computer: OpenComputer, task: TaskModel, acting: Acting) -> some View {
        modifier(TaskQuestions(computer: computer, task: task, acting: acting))
    }
}

private struct TaskQuestions: ViewModifier {
    let computer: OpenComputer
    let task: TaskModel
    @Bindable var acting: Acting

    func body(content: Content) -> some View {
        content
            .sheet(item: $acting.asked) { asked in
                QuestionSheet(task: task, asked: asked) { said in
                    acting.asked = nil
                    computer.toast = said
                    goOn(after: asked.action)
                }
            }
    }

    /// Once it is decided, there is nothing more to do here.
    private func goOn(after action: Action) {
        switch action {
        case .approve, .reject, .drop, .merge:
            if let next = task.view?.nextWaiting {
                computer.openTask(next.project, next.number)
            } else {
                computer.task = nil
            }
        default: task.refresh()
        }
    }
}

private struct QuestionSheet: View {
    @Environment(\.dismiss) private var dismiss
    @FocusState private var isWriting: Bool
    let task: TaskModel
    let asked: Acting.Asked
    let onDone: (String) -> Void
    @State private var text: String
    @State private var chosen: [UInt32]
    @State private var isWaiting = false
    @State private var problem: String?

    init(task: TaskModel, asked: Acting.Asked, onDone: @escaping (String) -> Void) {
        self.task = task
        self.asked = asked
        self.onDone = onDone
        _text = State(initialValue: asked.question.field?.text ?? "")
        _chosen = State(initialValue: asked.question.choices.map(\.chosen))
    }

    private var question: QuestionView { asked.question }

    var body: some View {
        FittedSheet {
            VStack(alignment: .leading, spacing: 14) {
                Text(question.title)
                    .face(.semibold, 20)
                    .foregroundStyle(Palette.ink)
                    .accessibilityAddTraits(.isHeader)
                if let title = task.view?.card.title {
                    Text(title).face(.semibold, 15).foregroundStyle(Palette.ink)
                }
                ForEach(question.facts, id: \.name) { fact in
                    Flow(gap: 10) {
                        Text(fact.name).face(.regular, 14).foregroundStyle(Palette.dim)
                        Text(fact.value).face(.mono, 14).foregroundStyle(Palette.body)
                    }
                }
                ForEach(question.says, id: \.self) { said in
                    Text(said).face(.regular, 15).foregroundStyle(Palette.body)
                }
                ForEach(question.warns, id: \.self) { warning in
                    Notice(text: warning)
                }
                ForEach(Array(question.choices.enumerated()), id: \.offset) { at, choice in
                    choiceView(at, choice)
                }
                if let field = question.field {
                    VStack(alignment: .leading, spacing: 6) {
                        if !question.says.contains(where: { $0.hasPrefix(field.label) }) {
                            Text(field.label)
                                .face(.regular, 14)
                                .foregroundStyle(Palette.muted)
                        }
                        WritingField(prompt: "", text: $text, lines: 4, isOneLine: field.isOneLine)
                            .focused($isWriting)
                            .accessibilityLabel(field.label)
                    }
                }
                if let problem { Notice(text: problem, tone: .stopped) }
            }
        } buttons: {
            Button("Cancel") { dismiss() }.buttonStyle(WideButton())
            Button(question.button, action: answer)
                .buttonStyle(WideButton(weight: question.isHarsh ? .harsh : .strong))
                .disabled(isWaiting || lacksText)
        }
        // A swipe by mistake does not throw away what was written.
        .interactiveDismissDisabled(isWaiting || text != question.field?.text ?? "")
        .onAppear { isWriting = question.field?.isNeeded == true }
    }

    private var lacksText: Bool {
        question.field?.isNeeded == true && text.allSatisfy(\.isWhitespace)
    }

    private func choiceView(_ at: Int, _ choice: ChoiceView) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(choice.label).face(.regular, 14).foregroundStyle(Palette.muted)
            ForEach(Array(choice.options.enumerated()), id: \.offset) { option, name in
                let isOn = chosen[at] == UInt32(option)
                Button { chosen[at] = UInt32(option) } label: {
                    HStack {
                        Text(name).face(.medium, 15).multilineTextAlignment(.leading)
                        Spacer()
                        if isOn { Image(systemName: "checkmark").font(.system(size: 13, weight: .bold)) }
                    }
                    .foregroundStyle(Palette.ink)
                    .padding(.horizontal, 12)
                    .frame(minHeight: 44)
                    .background(isOn ? Palette.chosen : Palette.card, in: .rect(cornerRadius: 9))
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(isOn ? .isSelected : [])
            }
        }
    }

    private func answer() {
        isWaiting = true
        problem = nil
        Task {
            do {
                onDone(try await task.answer(text, chosen))
            } catch {
                problem = error.says
            }
            isWaiting = false
        }
    }
}

/// What can be done, always at the same place. What goes on is at the right, next to the thumb.
struct TaskButtons: View {
    let view: TaskView
    let acting: Acting
    /// Only where there is room for it. Elsewhere it is below what is looked at.
    var onNext: ((UInt32) -> Void)?
    let begin: (Action) -> Void

    private struct Choice {
        let action: Action
        let step: StepView
    }

    private var all: [Choice] {
        view.steps.compactMap { step in step.action.map { Choice(action: $0, step: step) } }
    }

    private var large: [Choice] { Array(all.filter { $0.step.weight != .small }.prefix(2)) }

    private var others: [Choice] {
        all.filter { choice in !large.contains { $0.action == choice.action } }
    }

    var body: some View {
        if !all.isEmpty || view.then != nil || view.mayNot != nil || next != nil {
            VStack(alignment: .leading, spacing: 8) {
                if let then = view.then {
                    Text("\(Text("Then").foregroundStyle(Palette.yellow))  \(Text(then.text).foregroundStyle(then.isEarly ? Palette.yellow : Palette.dim))")
                        .face(.medium, 14)
                        .lineLimit(3)
                }
                if let mayNot = view.mayNot {
                    Text(mayNot).face(.regular, 13).foregroundStyle(Palette.dim)
                }
                HStack(spacing: 8) {
                    if !others.isEmpty || view.page != nil { menu }
                    ForEach(large.reversed(), id: \.action) { choice in
                        button(choice)
                    }
                    if let next {
                        nextButton(next)
                    } else if large.isEmpty {
                        Spacer(minLength: 0)
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 10)
            .padding(.bottom, 10)
            .background(Palette.panel)
        }
    }

    private var next: UInt32? { onNext == nil ? nil : view.next }

    private func nextButton(_ next: UInt32) -> some View {
        let isOnlyOne = !large.contains { $0.step.weight == .standsOut }
        let left = view.reasons.count { !$0.isSeen }
        return Button { onNext?(next) } label: {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text("Next to look at")
                Text("\(left) left").face(.mono, 13).opacity(0.75)
            }
        }
        .buttonStyle(WideButton(weight: isOnlyOne ? .strong : .normal))
        .accessibilityHint(view.reasons[Int(next)].title)
    }

    private func button(_ choice: Choice) -> some View {
        Button { begin(choice.action) } label: {
            if acting.busy == choice.action { ProgressView() } else { Text(choice.step.name) }
        }
        .buttonStyle(WideButton(weight: choice.step.weight == .standsOut ? .strong : .normal))
        .disabled(acting.busy != nil || !view.isRead)
        .accessibilityHint(choice.step.does)
    }

    private var menu: some View {
        Menu {
            ForEach(others, id: \.action) { choice in
                Button(role: choice.step.isHarsh ? .destructive : nil) {
                    begin(choice.action)
                } label: {
                    Text(choice.step.name)
                    Text(choice.step.does)
                }
            }
            if let page = view.page, let link = URL(string: page) {
                Link("Open on GitHub", destination: link)
            }
        } label: {
            Image(systemName: "ellipsis")
                .font(.system(size: 17, weight: .bold))
                .foregroundStyle(Palette.muted)
                .frame(width: 48, height: 46)
                .background(Palette.button, in: .rect(cornerRadius: 9))
        }
        .disabled(acting.busy != nil || !view.isRead)
        .accessibilityLabel("More that you can do")
    }
}
