import Observation
import SwiftUI

/// An action from the button to its end: what is asked first, and what was said then.
@MainActor @Observable
final class Acting {
    struct Question: Identifiable {
        /// It stays if the same is asked again about what the task is now.
        let id: UUID
        let action: Action
        let core: Asked
        let view: QuestionView
    }

    /// The question on the screen.
    var question: Question?
    private(set) var choices: [ChoiceView] = []
    /// Why the answer to it did not work.
    private(set) var problem: String?
    /// The button that waits for the computer.
    private(set) var busy: Action?

    func begin(_ action: Action, of task: TaskModel, in computer: OpenComputer) {
        guard busy == nil, question == nil else { return }
        if action == .talk, let view = task.view, view.hasOpenTalk {
            computer.openTalk(view.card.project, view.card.number)
            return
        }
        busy = action
        let core = task.core
        Task {
            do {
                let asked = try await offMain { try core.ask(action: action) }
                problem = nil
                show(asked, as: UUID(), for: action)
            } catch {
                computer.failed(task, error.says)
            }
            busy = nil
        }
    }

    private func show(_ asked: Asked, as id: UUID, for action: Action) {
        choices = asked.choices()
        question = Question(id: id, action: action, core: asked, view: asked.view())
    }

    /// The person wants to see the other options of a choice.
    func change(_ choice: Int) {
        question?.core.change(choice: UInt32(choice))
        choices = question?.core.choices() ?? []
    }

    func pick(_ option: Int, of choice: Int) {
        question?.core.pick(choice: UInt32(choice), option: UInt32(option))
        choices = question?.core.choices() ?? []
    }

    /// The answer can come when the person has closed the question, or is at another task.
    func answer(
        _ asked: Question, _ text: String, opensNext: Bool,
        of task: TaskModel, in computer: OpenComputer
    ) {
        guard busy == nil else { return }
        busy = asked.action
        problem = nil
        let core = task.core
        Task {
            var failure: String?
            var anew: Asked?
            do {
                computer.toast = try await offMain {
                    try asked.core.answer(text: text)
                }
            } catch Problem.GoneOn(let says) {
                do {
                    anew = try await offMain { try core.ask(action: asked.action) }
                    failure = says
                } catch {
                    failure = "\(says) \(error.says)"
                }
            } catch {
                failure = error.says
            }
            busy = nil
            let isShown = computer.task === task
            if let failure {
                if isShown && question?.id == asked.id {
                    if let anew { show(anew, as: asked.id, for: asked.action) }
                    problem = failure
                } else {
                    computer.failed(task, failure)
                }
            } else if question == nil || question?.id == asked.id {
                question = nil
                if isShown, asked.action == .talk, let card = task.view?.card {
                    computer.toast = nil
                    computer.openTalk(card.project, card.number)
                }
                if isShown, asked.view.endsTurn { leave(task, in: computer, opensNext: opensNext) }
            }
            computer.refresh()
        }
    }

    private func leave(_ task: TaskModel, in computer: OpenComputer, opensNext: Bool) {
        if opensNext, let next = task.view?.nextWaiting {
            computer.openTask(next.project, next.number)
        } else {
            computer.task = nil
        }
    }
}

extension View {
    func taskQuestions(computer: OpenComputer, task: TaskModel) -> some View {
        modifier(TaskQuestions(computer: computer, task: task, acting: task.acting))
    }
}

private struct TaskQuestions: ViewModifier {
    @Environment(Home.self) private var home
    let computer: OpenComputer
    let task: TaskModel
    @Bindable var acting: Acting

    func body(content: Content) -> some View {
        @Bindable var task = task
        content
            .sheet(item: $task.writing) { NoteSheet(target: $0) }
            .sheet(item: $acting.question) { asked in
            QuestionSheet(task: task, asked: asked) { text in
                acting.answer(asked, text, opensNext: home.opensNextTask, of: task, in: computer)
            }
            // With the text that is kept, if it is asked again.
            .id(ObjectIdentifier(asked.core))
        }
    }
}

private struct QuestionSheet: View {
    @Environment(Home.self) private var home
    @Environment(\.dismiss) private var dismiss
    @FocusState private var isWriting: Bool
    let task: TaskModel
    let asked: Acting.Question
    let onAnswer: (String) -> Void
    @State private var text: String

    init(task: TaskModel, asked: Acting.Question, onAnswer: @escaping (String) -> Void) {
        self.task = task
        self.asked = asked
        self.onAnswer = onAnswer
        // The sheet is made anew with another size of the window, and the person has written since.
        _text = State(initialValue: asked.core.text())
    }

    private var question: QuestionView { asked.view }
    private var isWaiting: Bool { task.acting.busy != nil }

    var body: some View {
        @Bindable var home = home
        FittedSheet(problem: task.acting.problem) {
            VStack(alignment: .leading, spacing: 14) {
                Text(question.title)
                    .face(.semibold, 20)
                    .foregroundStyle(Palette.ink)
                    .accessibilityAddTraits(.isHeader)
                if let title = task.view?.card.title {
                    Text(title).face(.regular, 15).foregroundStyle(Palette.ink)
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
                ForEach(Array(task.acting.choices.enumerated()), id: \.offset) { at, choice in
                    choiceView(at, choice)
                }
                if let field = question.field {
                    VStack(alignment: .leading, spacing: 6) {
                        if !question.says.contains(where: { $0.hasPrefix(field.label) }) {
                            Text(field.label)
                                .face(.regular, 14)
                                .foregroundStyle(Palette.muted)
                        }
                        WritingField(
                            prompt: "", name: field.label, text: $text, lines: 4,
                            isOneLine: field.isOneLine
                        )
                        .focused($isWriting)
                        if let remark = field.remark {
                            Text(remark).face(.regular, 14).foregroundStyle(Palette.yellow)
                        }
                    }
                }
                if question.endsTurn {
                    Toggle(say("Open the next task"), isOn: $home.opensNextTask)
                        .toggleStyle(SwitchStyle())
                }
            }
        } buttons: {
            Button(isWaiting ? say("Close") : say("Cancel")) { dismiss() }.buttonStyle(WideButton())
            Button(question.button) { onAnswer(text) }
                .buttonStyle(WideButton(weight: question.isHarsh ? .harsh : .strong))
                .disabled(isWaiting || lacksText)
        }
        .onChange(of: text) { _, text in asked.core.keep(text: text) }
        // A swipe by mistake does not interrupt the writing.
        .interactiveDismissDisabled(text != question.field?.text ?? "")
        .onAppear { isWriting = question.field?.isNeeded == true }
    }

    private var lacksText: Bool {
        question.field?.isNeeded == true && text.allSatisfy(\.isWhitespace)
    }

    private func choiceView(_ at: Int, _ choice: ChoiceView) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(choice.label).face(.regular, 14).foregroundStyle(Palette.muted)
            if choice.isOpen {
                ForEach(Array(choice.options.enumerated()), id: \.offset) { option, name in
                    optionView(name, isOn: choice.chosen == UInt32(option)) {
                        task.acting.pick(option, of: at)
                    }
                }
            } else {
                HStack(spacing: 12) {
                    Text(choice.options[Int(choice.chosen)])
                        .face(.medium, 15)
                        .foregroundStyle(Palette.ink)
                    Button(say("Change")) { task.acting.change(at) }
                        .face(.regular, 14)
                        .foregroundStyle(Palette.muted)
                        .frame(minHeight: 44)
                        .accessibilityHint(say("Shows the other ways"))
                }
            }
        }
    }

    private func optionView(
        _ name: String, isOn: Bool, choose: @escaping () -> Void
    ) -> some View {
        Button(action: choose) {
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
        if !all.isEmpty || view.then != nil || next != nil {
            VStack(alignment: .leading, spacing: 8) {
                if let then = view.then {
                    Text("\(Text(say("Then")).foregroundStyle(Palette.yellow))  \(Text(then.text).foregroundStyle(then.isEarly ? Palette.yellow : Palette.dim))")
                        .face(.medium, 14)
                        .lineLimit(3)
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
                .fixedSize(horizontal: false, vertical: true)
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
                Text(say("Next to look at"))
                Text(say("{count} left", ["count": "\(left)"])).face(.mono, 13).opacity(0.75)
            }
        }
        .buttonStyle(WideButton(weight: isOnlyOne ? .strong : .normal, isInRow: true))
        .accessibilityHint(view.reasons[Int(next)].title)
    }

    private func button(_ choice: Choice) -> some View {
        Button { begin(choice.action) } label: {
            if acting.busy == choice.action { ProgressView() } else { Text(choice.step.name) }
        }
        .buttonStyle(
            WideButton(weight: choice.step.weight == .standsOut ? .strong : .normal, isInRow: true)
        )
        .disabled(acting.busy != nil || view.isSending || !view.isRead)
        .accessibilityLabel(choice.step.name)
        .accessibilityHint(choice.step.does)
    }

    private var menu: some View {
        StepMenu(steps: others.map(\.step), page: view.page, begin: begin)
            .equatable()
            .disabled(acting.busy != nil || view.isSending || !view.isRead)
    }
}

/// It is made anew only if something else is in it: an open menu that is replaced loses a tap.
private struct StepMenu: View, Equatable {
    let steps: [StepView]
    let page: String?
    let begin: (Action) -> Void

    nonisolated static func == (one: Self, other: Self) -> Bool {
        one.steps == other.steps && one.page == other.page
    }

    var body: some View {
        Menu {
            ForEach(steps, id: \.action) { step in
                Button(role: step.isHarsh ? .destructive : nil) {
                    if let action = step.action { begin(action) }
                } label: {
                    Text(step.name)
                    Text(step.does)
                }
            }
            if let page, let link = URL(string: page) {
                Link(say("Open on GitHub"), destination: link)
            }
        } label: {
            Image(systemName: "ellipsis")
                .font(.system(size: 17, weight: .bold))
                .foregroundStyle(Palette.muted)
                .frame(width: 48, height: 46)
                .background(Palette.button, in: .rect(cornerRadius: 9))
        }
        .accessibilityLabel(say("More that you can do"))
    }
}
