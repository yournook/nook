// Package span is about ranges of whole numbers.
package span

import (
	"errors"
	"fmt"
	"os"
	"strings"
	"testing"
)

func TestParse(t *testing.T) {
	for _, test := range []struct {
		text string
		want Span
	}{
		{"1-3", Span{1, 3}},
		{"7", Span{7, 7}},
		{" 2 - 4 ", Span{2, 4}},
	} {
		got, err := Parse(test.text)
		if err != nil {
			t.Fatalf("Parse(%q): %v", test.text, err)
		}
		if got != test.want {
			t.Errorf("Parse(%q) = %v, want %v", test.text, got, test.want)
		}
	}
}

func TestParseRejects(t *testing.T) {
	for _, text := range []string{"", "a", "3-1", "1-2-3"} {
		t.Run(text, func(t *testing.T) {
			_, err := Parse(text)
			if !errors.Is(err, ErrSyntax) {
				t.Errorf("Parse(%q) failed with %v", text, err)
			}
			if err != nil && !strings.Contains(err.Error(), text) {
				t.Error("the error does not name the text")
			}
		})
	}
}

func TestLen(t *testing.T) {
	t.Run("one", func(t *testing.T) {
		if got := (Span{4, 4}).Len(); got != 1 {
			t.Errorf("got %d", got)
		}
	})
	t.Run("many", func(t *testing.T) {
		if got := (Span{4, 9}).Len(); got != 6 {
			t.Errorf("got %d", got)
		}
	})
}

func TestReadFile(t *testing.T) {
	if testing.Short() {
		t.Skip("reads a large file")
	}
	path := writeSpans(t, 100_000)
	file, err := os.Open(path)
	if err != nil {
		t.Fatal(err)
	}
	defer file.Close()
	spans, err := ReadAll(file)
	if err != nil {
		t.Fatal(err)
	}
	if len(spans) != 100_000 {
		t.Errorf("got %d spans", len(spans))
	}
}

// writeSpans is used by TestReadFile and is no test.
func writeSpans(t *testing.T, count int) string {
	t.Helper()
	path := t.TempDir() + "/spans"
	text := strings.Repeat("1-2\n", count)
	if err := os.WriteFile(path, []byte(text), 0o600); err != nil {
		panic(err)
	}
	return path
}

func FuzzParse(f *testing.F) {
	f.Add("1-3")
	f.Fuzz(func(t *testing.T, text string) {
		span, err := Parse(text)
		if err != nil {
			return
		}
		again, err := Parse(span.String())
		if err != nil {
			t.Fatalf("%v: %v", span, err)
		}
		if again != span {
			t.Errorf("%v became %v", span, again)
		}
	})
}

func ExampleSpan_String() {
	fmt.Println(Span{1, 3})
	// Output: 1-3
}

func ExampleMerge() {
	for _, span := range Merge([]Span{{1, 3}, {2, 5}, {8, 9}}) {
		fmt.Println(span)
	}

	// Unordered output:
	// 1-5
	// 8-9
}
