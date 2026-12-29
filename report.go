package main

import (
	"encoding/json/v2"
	"errors"
	"fmt"
	"os"
)

// asJSON is on when a program started us: lists on stdout are JSON, and stderr has one notice on every line.
var asJSON bool

type notice struct {
	Event   string `json:"event"`
	Code    string `json:"code,omitzero"`
	Percent *int64 `json:"percent,omitzero"`
	Text    string `json:"text,omitzero"`
}

func (n notice) send() {
	b, err := json.Marshal(n)
	if err != nil {
		panic(err)
	}
	fmt.Fprintf(os.Stderr, "%s\n", b)
}

// tell says what is going on. The event is for programs, the text for people.
func tell(event, format string, args ...any) {
	notice{Event: event, Text: fmt.Sprintf(format, args...)}.tell()
}

func (n notice) tell() {
	if asJSON {
		n.send()
		return
	}
	if n.Event == "warning" {
		n.Text = "vm: " + n.Text
	}
	fmt.Fprintln(os.Stderr, n.Text)
}

// problem is an error that programs can tell from the others by its code.
type problem struct {
	error
	code string
}

func (p problem) Unwrap() error { return p.error }

func problemf(code, format string, args ...any) error {
	return problem{fmt.Errorf(format, args...), code}
}

func tellError(err error) {
	if !asJSON {
		fmt.Fprintln(os.Stderr, "vm:", err)
		return
	}
	p, _ := errors.AsType[problem](err)
	notice{Event: "error", Code: p.code, Text: err.Error()}.send()
}

func printJSON(value any) error {
	b, err := json.Marshal(value)
	if err != nil {
		return err
	}
	_, err = fmt.Printf("%s\n", b)
	return err
}
