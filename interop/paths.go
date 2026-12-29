package interop

import (
	"path"
	"strings"
)

const driveC = "/mnt/c"

// WindowsPath returns the Windows name of an absolute path in the machine, or false if Windows cannot see it.
// drive is the letter that the disk of the machine has in Windows, or empty.
func WindowsPath(p, drive string) (string, bool) {
	p = path.Clean(p)
	if rest, ok := strings.CutPrefix(p, driveC); ok && (rest == "" || rest[0] == '/') {
		p, drive = path.Join("/", rest), "C:"
	}
	if drive == "" || !path.IsAbs(p) {
		return "", false
	}
	return drive + strings.ReplaceAll(p, "/", `\`), true
}

// LinuxPath returns where the machine sees an absolute Windows path, or false if it does not.
func LinuxPath(p, drive string) (string, bool) {
	p = ForwardSlashes(p)
	if len(p) < 3 || p[2] != '/' {
		return "", false
	}
	switch letter := strings.ToUpper(p[:2]); letter {
	case "C:":
		return path.Join(driveC, p[3:]), true
	case drive:
		return path.Clean(p[2:]), true
	}
	return "", false
}

func ForwardSlashes(p string) string {
	return strings.ReplaceAll(p, `\`, "/")
}
