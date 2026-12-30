# Stands in for Claude Code in the tests of `nook lead` and in scripts/e2e.sh. claude.pl stands in for
# the one that does tasks and runs hooks.
#
# It says whether its conversation is new. For each line that a person types, it does what follows `run `
# in a shell, and answers. With a prompt, it is the agent of a task, and changes a file.
#
# It knows nothing of rules that ask, so its commands run at once, as after a yes of the person.
use strict;
use warnings;
$| = 1;
my %option;
while (@ARGV) {
    my $name = shift;
    last if $name eq '--';
    $option{$name} = shift if $name =~ /^--(settings|append-system-prompt|session-id|resume)$/;
}
if (@ARGV) {
    open my $file, '>', 'work' or die "no file: $!";
    print $file "done\n";
    close $file;
    exit 0;
}
print $option{'--resume'} ? "goes on\n" : "is new\n";
while (my $line = <STDIN>) {
    chomp $line;
    system 'sh', '-c', $1 if $line =~ /^run (.*)/;
    print "answer to <$line>\n";
}
