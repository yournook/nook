//! Tests of `nook lead`, from the command through the daemon to a fake Claude Code and back. They
//! protect `docs/lead.md` and `docs/status-json/lead.md`.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use common::{LONG, StopDaemon, fail, is_alive, pid_in_lock, succeed};
use nook_test_support::{
    TempHome, Terminal, TerminalOptions, TestRepo, wait_until, write_executable,
};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::Value;

const DOCUMENT: &str = include_str!("../../../docs/status-json/lead.md");

/// Runs the hooks that it is given, as Claude Code does. For each line that a person types, it says
/// which commit Nook has told it, does what follows `run `, asks its MCP server for a task with the
/// title after `task `, and answers.
const AGENT: &str = r#"use strict;
use warnings;
use IPC::Open2;
use JSON::PP;
$| = 1;
binmode STDOUT, ':utf8';
my %option;
while (@ARGV) {
    my $name = shift;
    last if $name eq '--';
    $option{$name} = shift if $name =~ /^--(settings|mcp-config|session-id|resume)$/;
}
sub read_json {
    open my $file, '<', $_[0] or die "no $_[0]: $!";
    local $/;
    return decode_json(<$file>);
}
my $settings = read_json($option{'--settings'});

my $calls = 0;
sub add_task {
    my ($title) = @_;
    $calls++;
    my ($server) = values %{ read_json($option{'--mcp-config'})->{mcpServers} };
    my $pid = open2(my $from, my $to, $server->{command}, @{ $server->{args} });
    my $ask = sub {
        my ($method, $params) = @_;
        print $to encode_json({
            jsonrpc => '2.0', id => 1, method => $method, params => $params,
        }), "\n";
        return decode_json(scalar <$from>)->{result};
    };
    $ask->('initialize', { protocolVersion => '2025-06-18' });
    my $answer = $ask->('tools/call', {
        name => $ask->('tools/list', {})->{tools}[0]{name},
        arguments => { title => $title, prompt => 'Do it.' },
        _meta => { 'claudecode/toolUseId' => "toolu_$calls" },
    });
    close $to;
    waitpid $pid, 0;
    print "$answer->{content}[0]{text}\n";
}

my $session = $option{'--session-id'} // $option{'--resume'};
my $transcript = "$ENV{HOME}/$session.jsonl";

sub hook {
    my ($event, %more) = @_;
    my $input = "$ENV{HOME}/input-$$";
    open my $file, '>', $input or die "no input: $!";
    print $file encode_json({
        hook_event_name => $event, session_id => $session, transcript_path => $transcript, %more,
    });
    close $file;
    my $said = '';
    for my $hook (map { @{ $_->{hooks} } } @{ $settings->{hooks}{$event} || [] }) {
        my @command = ('sh', '-c', 'exec < "$1"; eval "$2"', 'sh', $input, $hook->{command});
        open my $answer, '-|', @command or die "no hook: $!";
        local $/;
        $said .= <$answer> // '';
        close $answer;
    }
    return $said;
}

hook('SessionStart', source => 'startup');
print $option{'--resume'} ? "goes on\n" : "is new\n";
while (my $line = <STDIN>) {
    chomp $line;
    my $answer = decode_json(hook('UserPromptSubmit', prompt => $line));
    my $told = $answer->{hookSpecificOutput}{additionalContext};
    print "reads $1\n" if $told =~ /at the commit ([0-9a-f]{12})/;
    open my $file, '>>', $transcript or die "no transcript: $!";
    print $file "{\"type\":\"user\"}\n";
    close $file;
    system 'sh', '-c', $1 if $line =~ /^run (.*)/;
    add_task($1) if $line =~ /^task (.*)/;
    hook('Stop', stop_hook_active => JSON::PP::false, last_assistant_message => 'done');
    print "answer to <$line>\n";
}
"#;

/// The project `app`, whose agent is [`AGENT`].
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let (agent, script) = (home.path().join("claude"), home.path().join("claude.pl"));
        fs::write(&script, AGENT).expect("the script should be written");
        let runs = format!("#!/bin/sh\nexec perl '{}' \"$@\"\n", script.display());
        write_executable(&agent, &runs);
        // The sandbox of Claude Code needs them on Linux.
        let bin = home.path().join("bin");
        fs::create_dir(&bin).expect("the directory should be created");
        for program in ["bwrap", "socat"] {
            write_executable(&bin.join(program), "#!/bin/sh\n");
        }
        let profile = format!("PATH='{}':$PATH\n", bin.display());
        fs::write(home.path().join(".profile"), profile).expect("the profile should be written");
        let repo = TestRepo::init(home.path().join("app"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"claude\"\nkind = \"claude-code\"\ncommand = \"{}\"\n\
             args = [\"--\", \"{{prompt}}\"]\ninteractive_args = [\"--\", \"{{prompt}}\"]\n",
            agent.display(),
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(args)
            .env("SHELL", "/bin/sh")
            .current_dir(self.repo.path());
        command
    }

    #[track_caller]
    fn nook(&self, args: &[&str]) -> String {
        let output = self.command(args).output();
        succeed(&output.expect("nook should run"))
    }

    #[track_caller]
    fn refused(&self, args: &[&str]) -> String {
        let output = self.command(args).output();
        fail(&output.expect("nook should run"))
    }

    /// `nook lead`, once the terminal shows `text`.
    #[track_caller]
    fn talk(&self, text: &str) -> Terminal {
        let options = TerminalOptions::default().size(40, 240);
        let terminal = Terminal::spawn(self.command(&["lead"]), &options);
        terminal.wait_for_text(LONG, text);
        terminal
    }

    /// The first digits of the last commit of the project, as the agent prints them.
    fn commit(&self) -> String {
        self.repo.git(&["rev-parse", "HEAD"])[..12].to_owned()
    }

    fn status(&self) -> Value {
        let printed = self.nook(&["lead", "status", "--json"]);
        serde_json::from_str(&printed).expect("the output is JSON")
    }

    /// The file `name` in what is kept of the first change of the `conversation`.
    fn kept(&self, conversation: u32, name: &str) -> PathBuf {
        let kept = format!("leads/app/conversations/{conversation}/changes/1/files/{name}");
        self.home.nook_dir().join(kept)
    }

    /// Asserts that the project of the person has only what they have committed.
    #[track_caller]
    fn assert_untouched(&self) {
        assert_eq!(self.repo.git(&["status", "--porcelain"]), "");
    }
}

/// Sends the `message`, and waits for the answer.
#[track_caller]
fn asks(terminal: &Terminal, message: &str) {
    terminal.send(format!("{message}\r").as_bytes());
    terminal.wait_for_text(LONG, &format!("answer to <{message}>"));
}

/// Leaves the lead with ctrl+g q, and returns what is on the screen then.
#[track_caller]
fn leaves(mut terminal: Terminal) -> String {
    terminal.send(b"\x07q");
    let status = terminal.wait_for_exit(LONG);
    assert!(status.success(), "{}", terminal.screen_text());
    terminal.screen_text()
}

#[test]
fn a_person_talks_with_the_lead_leaves_it_and_comes_back() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.talk("is new");
    asks(&terminal, "hello");
    terminal.wait_for_text(LONG, &format!("reads {}", fixture.commit()));
    let screen = leaves(terminal);
    assert!(
        screen.contains("the lead of app is the agent \"claude\", and changes nothing"),
        "{screen}"
    );
    assert!(
        screen.contains("left the lead of app, which goes on; `nook lead` comes back to it"),
        "{screen}"
    );

    // It is the same screen of the same program, and the next message brings the next commit.
    fixture.repo.write("next", "x").commit("next");
    let terminal = fixture.talk("answer to <hello>");
    assert!(terminal.screen_text().contains("is new"));
    asks(&terminal, "again");
    terminal.wait_for_text(LONG, &format!("reads {}", fixture.commit()));
    leaves(terminal);
    fixture.assert_untouched();
}

#[test]
fn a_change_of_the_lead_is_taken_away_kept_and_shown() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.talk("is new");
    asks(&terminal, "run echo x > stray");
    let screen = leaves(terminal);
    let kept = fixture.kept(1, "stray");
    let files = kept.parent().expect("it is in a directory");
    let says = format!(
        "Nook took away what the lead changed: stray; it is kept in {}",
        files.display()
    );
    assert!(screen.contains(&says), "{screen}");
    assert_eq!(fs::read_to_string(&kept).expect("it is kept"), "x\n");
    let copy = fixture.home.nook_dir().join("leads/app/copy");
    assert!(copy.join("nook.toml").exists() && !copy.join("stray").exists());
    fixture.assert_untouched();
}

/// The project is stopped once the lead runs, so that the task stays in the queue.
#[test]
fn a_task_that_the_lead_makes_is_in_the_queue_and_everybody_sees_whose_it_is() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.talk("is new");
    fixture.nook(&["project", "stop"]);
    asks(&terminal, "task Retry failed uploads");
    let line = "+ task 1 for app · Retry failed uploads · queued";
    terminal.wait_for_text(LONG, line);
    terminal.wait_for_text(LONG, "It is in the queue: ");
    let screen = leaves(terminal);
    let (_, end) = screen
        .split_once("left the lead of app")
        .expect("it says so");
    assert!(end.contains(line), "{screen}");

    let status = fixture.nook(&["lead", "status"]);
    assert!(status.contains(line), "{status}");
    let task = fixture.nook(&["status", "1"]);
    let says = "from the lead of app, conversation 1";
    assert!(task.contains(says), "{task}");
    let task = fixture.nook(&["status", "1", "--json"]);
    let task: Value = serde_json::from_str(&task).expect("the output is JSON");
    let by_lead = serde_json::json!({
        "project": "app", "label": "app", "conversation": 1, "call": "toolu_1",
    });
    assert_eq!(task["task"]["by_lead"], by_lead);

    fixture.nook(&["task", "drop", "1"]);
    let status = fixture.nook(&["lead", "status"]);
    let dropped = "+ task 1 for app · Retry failed uploads · dropped";
    assert!(status.contains(dropped), "{status}");

    // Whoever comes back reads at the end only what is new, also if somebody cleared it meanwhile.
    fixture.nook(&["project", "start"]);
    let mut terminal = fixture.talk("answer to <task Retry failed uploads>");
    fixture.nook(&["project", "stop"]);
    asks(&terminal, "task Name the file");
    let new = "+ task 2 for app · Name the file · queued";
    let cleared = fixture.nook(&["lead", "clear"]);
    assert!(
        cleared.contains(dropped) && cleared.contains(new),
        "{cleared}"
    );
    terminal.wait_for_exit(LONG);
    let screen = terminal.screen_text();
    let (_, end) = screen
        .split_once("the session has ended")
        .expect("it says so");
    assert!(end.contains(new) && !end.contains("+ task 1"), "{screen}");
    fixture.assert_untouched();
}

#[test]
fn a_cleared_conversation_can_be_read_and_the_next_one_is_new() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let nobody = fixture.nook(&["lead", "list"]);
    let says = "nobody has talked with the lead of app yet; `nook lead` does\n";
    assert_eq!(nobody, says);

    // It is cleared for whoever talks, also while the lead works.
    let mut terminal = fixture.talk("is new");
    asks(&terminal, "hello");
    terminal.send(b"run touch \"$HOME/works\"; exec sleep 600\r");
    let works = fixture.home.path().join("works");
    wait_until(LONG, || works.exists().then_some(()).ok_or("it works"));
    assert_eq!(fixture.status()["leads"][0]["state"], "working");
    let cleared = fixture.nook(&["lead", "clear"]);
    let says = "cleared the conversation 1 with the lead of app; `nook lead log 1` prints it, and \
                `nook lead` begins a new one\n";
    assert_eq!(cleared, says);
    terminal.wait_for_exit(LONG);
    let screen = terminal.screen_text();
    let says = "the last conversation with the lead of this project was cleared";
    assert!(screen.contains(says), "{screen}");

    let refused = fixture.refused(&["lead", "clear"]);
    assert!(refused.contains("was cleared"), "{refused}");
    let log = fixture.nook(&["lead", "log", "1"]);
    assert!(log.contains("answer to <hello>"), "{log}");

    let terminal = fixture.talk("is new");
    asks(&terminal, "run echo x > stray");
    fixture.nook(&["project", "stop"]);
    asks(&terminal, "task Retry failed uploads");
    leaves(terminal);
    let log = fixture.nook(&["lead", "log"]);
    assert!(log.contains("answer to <run echo x > stray>"), "{log}");
    assert!(!log.contains("answer to <hello>"), "{log}");
    let refused = fixture.refused(&["lead", "log", "3"]);
    assert!(
        refused.contains("there is no conversation 3 with the lead of this project, only 1, 2"),
        "{refused}"
    );
    let list = fixture.nook(&["lead", "list"]);
    let list: Vec<_> = list.split_whitespace().collect();
    assert_eq!(list, ["2", "waiting", "1", "is", "over"]);

    // The example of the document has a turn that nobody has seen yet.
    let mut actual = fixture.status();
    let lead = &mut actual["leads"][0];
    let commit = lead["commit"].take();
    assert!(commit.as_str().unwrap().starts_with(&fixture.commit()));
    let files = lead["changes"][0]["files"].take();
    assert_eq!(
        files,
        fixture.kept(2, "").to_str().unwrap().trim_end_matches('/')
    );
    assert_eq!(lead["state"].take(), "waiting");
    let example = DOCUMENT.split("```json\n").nth(1).unwrap();
    let mut example: Value =
        serde_json::from_str(example.split("```").next().unwrap()).expect("it is JSON");
    let lead = &mut example["leads"][0];
    lead["commit"].take();
    lead["changes"][0]["files"].take();
    lead["state"].take();
    assert_eq!(actual, example);
}

#[test]
fn after_a_daemon_was_killed_the_conversation_goes_on_and_nothing_runs_twice() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let mut terminal = fixture.talk("is new");
    asks(&terminal, "hello");
    // It ignores that its terminal is gone, as a program can.
    terminal.send(
        b"run trap '' HUP; echo x > stray; echo $$ > \"$HOME/p\"; mv \"$HOME/p\" \"$HOME/pid\"; sleep 600\r",
    );
    let file = fixture.home.path().join("pid");
    let pid = wait_until(LONG, || fs::read_to_string(&file));
    let pid = Pid::from_raw(pid.trim().parse().unwrap()).unwrap();
    let daemon = pid_in_lock(&fixture.home).expect("the daemon runs");
    kill_process(daemon, Signal::KILL).expect("the daemon should be killed");
    let status = terminal.wait_for_exit(LONG);
    let screen = terminal.screen_text();
    assert!(!status.success(), "{screen}");
    assert!(
        screen.contains("the session has ended; the daemon has stopped"),
        "{screen}"
    );
    assert!(screen.contains("Nook cannot say now which"), "{screen}");
    assert!(is_alive(pid), "only the daemon was killed");

    let terminal = fixture.talk("goes on");
    assert!(!is_alive(pid), "the next daemon ended it");
    let screen = leaves(terminal);
    let says = "Nook took away what the lead changed: stray; it is kept in ";
    assert!(screen.contains(says), "{screen}");
    let kept = fs::read_to_string(fixture.kept(1, "stray"));
    assert_eq!(kept.expect("it is kept"), "x\n");
    assert_eq!(fixture.status()["leads"][0]["conversation"], 1);
}

#[test]
fn nobody_talks_without_a_terminal_but_the_status_can_be_read() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.refused(&["lead"]);
    assert!(!fixture.home.nook_dir().join("leads").exists());
    let status = fixture.nook(&["lead", "status"]);
    let status: Vec<_> = status.split_whitespace().collect();
    assert_eq!(status, ["app", "waiting", "no", "conversation"]);
}
