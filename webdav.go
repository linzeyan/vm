package main

import (
	"context"
	"encoding/xml"
	"errors"
	"fmt"
	"net/http"
	"os"
	"path"
	"slices"
	"strconv"
	"strings"
	"sync/atomic"
	"time"

	"github.com/pkg/sftp"
	"golang.org/x/net/webdav"

	"vm/interop"
)

// guestFiles are the files of the machine, for a WebDAV server on Windows. The connection behind them can be replaced.
type guestFiles struct {
	client     atomic.Pointer[sftp.Client]
	groups     atomic.Value // []string, of the user we are in the machine
	used       chan string  // lines for interop.Watch
	refreshing atomic.Value
}

// request is what we remember while we answer Windows once. It keeps us from asking the machine for every file several times.
type request struct {
	http.ResponseWriter
	files  map[string]os.FileInfo
	denied bool
}

type requestKey struct{}

// WriteHeader says "forbidden" when that is the reason. The server says "not found" for it, and Windows believes that.
func (q *request) WriteHeader(status int) {
	if q.denied && status >= 400 {
		status = http.StatusForbidden
	}
	q.ResponseWriter.WriteHeader(status)
}

// note keeps the reason why something failed for WriteHeader.
func note(ctx context.Context, err error) error {
	if q := requestOf(ctx); errors.Is(err, os.ErrPermission) {
		q.denied = true
	}
	return err
}

func requestOf(ctx context.Context) *request {
	return ctx.Value(requestKey{}).(*request)
}

// handler answers for the files below prefix, and nowhere else.
func (g *guestFiles) handler(prefix string) http.Handler {
	h := &webdav.Handler{Prefix: prefix, FileSystem: g, LockSystem: webdav.NewMemLS()}
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method == "PROPFIND" && r.URL.Path == "/" {
			g.sendSpace(w)
			return
		}
		file, ok := strings.CutPrefix(r.URL.Path, prefix)
		if !ok {
			http.NotFound(w, r)
			return
		}
		file = absolute(file)
		if err := g.allowed(r, file); errors.Is(err, os.ErrPermission) {
			http.Error(w, err.Error(), http.StatusForbidden)
			return
		}
		if (r.Method == "LOCK" || r.Method == http.MethodPut) && !g.fits(r.ContentLength, file) {
			http.Error(w, "no space left in the machine", http.StatusInsufficientStorage)
			return
		}
		switch depth := r.Header.Get("Depth"); {
		case r.Method == http.MethodGet, r.Method == "PROPFIND" && depth == "0":
			g.use(interop.Read, file)
		case r.Method == "PROPFIND" && depth == "1":
			g.use(interop.Listed, file)
		}
		q := &request{ResponseWriter: w, files: map[string]os.FileInfo{}}
		h.ServeHTTP(q, r.WithContext(context.WithValue(r.Context(), requestKey{}, q)))
		if r.Method == http.MethodPut || r.Method == "PROPPATCH" {
			g.use(interop.Written, file)
		}
	})
}

// sendSpace tells Windows the size of the drive. It asks for that at the top of the server instead of in our folder.
func (g *guestFiles) sendSpace(w http.ResponseWriter) {
	disk, err := g.client.Load().StatVFS("/")
	if err != nil {
		http.Error(w, err.Error(), http.StatusInternalServerError)
		return
	}
	w.Header().Set("Content-Type", "text/xml; charset=utf-8")
	w.WriteHeader(http.StatusMultiStatus)
	fmt.Fprintf(w, `<?xml version="1.0" encoding="UTF-8"?><D:multistatus xmlns:D="DAV:"><D:response><D:href>/</D:href>`+
		`<D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype><D:%s>%d</D:%s><D:%s>%d</D:%s></D:prop>`+
		`<D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>`,
		freeSpace, disk.Frsize*disk.Bavail, freeSpace, totalSpace, disk.TotalSpace(), totalSpace)
}

// allowed finds out what would fail too late: Windows does not report an error after it opened a file for writing,
// and a listing or a file cannot fail any more after its first part was sent.
func (g *guestFiles) allowed(r *http.Request, file string) error {
	client := g.client.Load()
	flag := os.O_RDONLY
	switch {
	case r.Method == "PROPFIND" && r.Header.Get("Depth") == "1":
	case r.Method == http.MethodGet:
	case r.Method == "LOCK":
		flag = os.O_WRONLY
	default:
		return nil
	}
	if info, err := client.Stat(file); err == nil && !info.IsDir() && !info.Mode().IsRegular() {
		return os.ErrPermission
	}
	f, err := client.OpenFile(file, flag)
	if err != nil {
		return err
	}
	return f.Close()
}

// fits also keeps room for what Windows writes after it opened a file, because it does not say how much that will be.
func (g *guestFiles) fits(size int64, file string) bool {
	const room = 50_000_000
	disk, err := g.client.Load().StatVFS(path.Dir(file))
	return err != nil || disk.Blocks == 0 || int64(disk.Frsize*disk.Bavail) >= max(room, size)
}

func (g *guestFiles) use(how, file string) {
	if _, onC := interop.WindowsPath(file, ""); onC || g.refreshing.Load() == file {
		return
	}
	select {
	case g.used <- fmt.Sprintf("%s %q", how, file):
	default:
	}
}

// guestFile opens the file when it is needed: a listing asks for every file in a folder, but only to know its size.
type guestFile struct {
	files   *guestFiles
	request *request
	path    string
	info    os.FileInfo
	*sftp.File
}

type guestInfo struct{ os.FileInfo }

// absolute is needed because the server calls its top folder "".
func absolute(name string) string {
	return path.Join("/", name)
}

func (g *guestFiles) Mkdir(ctx context.Context, name string, _ os.FileMode) error {
	return note(ctx, g.client.Load().Mkdir(absolute(name)))
}

func (g *guestFiles) RemoveAll(ctx context.Context, name string) error {
	return note(ctx, g.client.Load().RemoveAll(absolute(name)))
}

func (g *guestFiles) Rename(ctx context.Context, from, to string) error {
	return note(ctx, g.client.Load().PosixRename(absolute(from), absolute(to)))
}

func (g *guestFiles) Stat(ctx context.Context, name string) (os.FileInfo, error) {
	name = absolute(name)
	if info := requestOf(ctx).files[name]; info != nil {
		return info, nil
	}
	info, err := g.client.Load().Stat(name)
	if err != nil {
		return nil, note(ctx, err)
	}
	if !info.IsDir() && !info.Mode().IsRegular() {
		return nil, note(ctx, os.ErrPermission)
	}
	return guestInfo{info}, nil
}

func (g *guestFiles) OpenFile(ctx context.Context, name string, flag int, _ os.FileMode) (webdav.File, error) {
	name = absolute(name)
	q := requestOf(ctx)
	info, err := g.Stat(ctx, name)
	if err != nil && (flag&os.O_CREATE == 0 || !os.IsNotExist(err)) {
		return nil, err
	}
	f := &guestFile{files: g, request: q, path: name, info: info}
	if flag&(os.O_CREATE|os.O_TRUNC) != 0 {
		delete(q.files, name)
		if f.File, err = g.client.Load().OpenFile(name, flag); err != nil {
			return nil, note(ctx, err)
		}
	}
	return f, nil
}

func (f *guestFile) open() (err error) {
	if f.File == nil {
		f.File, err = f.files.client.Load().Open(f.path)
	}
	return err
}

func (f *guestFile) Read(b []byte) (int, error) {
	if err := f.open(); err != nil {
		return 0, err
	}
	return f.File.Read(b)
}

func (f *guestFile) Seek(offset int64, whence int) (int64, error) {
	if err := f.open(); err != nil {
		return 0, err
	}
	return f.File.Seek(offset, whence)
}

func (f *guestFile) Close() error {
	if f.File == nil {
		return nil
	}
	return f.File.Close()
}

func (f *guestFile) Stat() (os.FileInfo, error) {
	if f.File == nil {
		return f.info, nil
	}
	info, err := f.File.Stat()
	if err != nil {
		return nil, err
	}
	return guestInfo{info}, nil
}

// Readdir follows links, and leaves out what Windows cannot open.
func (f *guestFile) Readdir(int) ([]os.FileInfo, error) {
	client := f.files.client.Load()
	entries, err := client.ReadDir(f.path)
	if err != nil {
		return nil, err
	}
	infos := make([]os.FileInfo, 0, len(entries))
	for _, entry := range entries {
		if !validInWindows(entry.Name()) {
			continue
		}
		name := path.Join(f.path, entry.Name())
		if entry.Mode()&os.ModeSymlink != 0 {
			if entry, err = client.Stat(name); err != nil {
				continue
			}
		}
		if !entry.IsDir() && !entry.Mode().IsRegular() {
			continue
		}
		info := guestInfo{entry}
		infos = append(infos, info)
		f.request.files[name] = info
	}
	return infos, nil
}

// validInWindows is important for a whole folder: PowerShell shows none of it when one name is not valid.
func validInWindows(name string) bool {
	return !strings.ContainsFunc(name, func(r rune) bool { return r < ' ' || strings.ContainsRune(`\:*?"<>|`, r) }) &&
		!strings.HasSuffix(name, ".") && !strings.HasSuffix(name, " ")
}

// ContentType keeps the server from opening every file to guess it.
func (guestInfo) ContentType(context.Context) (string, error) {
	return "application/octet-stream", nil
}

// What Windows calls the sizes of a drive.
const (
	freeSpace  = "availablespace"
	totalSpace = "totalspace"
)

// DeadProps marks files as read-only that we cannot change. Without it many programs save a file and never learn that it failed.
// The top folder says that we know the size of the drive, so that Windows asks for it.
func (f *guestFile) DeadProps() (map[xml.Name]webdav.Property, error) {
	props := map[xml.Name]webdav.Property{}
	if f.path == "/" {
		for _, size := range []string{freeSpace, totalSpace} {
			name := xml.Name{Space: "DAV:", Local: size}
			props[name] = webdav.Property{XMLName: name, InnerXML: []byte("0")}
		}
	}
	groups, _ := f.files.groups.Load().([]string)
	if stat, ok := f.info.Sys().(*sftp.FileStat); ok && !f.info.IsDir() && !writable(stat, groups) {
		name := xml.Name{Space: "urn:schemas-microsoft-com:", Local: "Win32FileAttributes"}
		props[name] = webdav.Property{XMLName: name, InnerXML: []byte("00000001")}
	}
	return props, nil
}

func writable(stat *sftp.FileStat, groups []string) bool {
	switch {
	case stat.UID == guestUserID:
		return stat.Mode&0o200 != 0
	case slices.Contains(groups, strconv.Itoa(int(stat.GID))):
		return stat.Mode&0o020 != 0
	}
	return stat.Mode&0o002 != 0
}

// Patch sets the time of a file that Windows copies here. The other properties Windows sends have no place in Linux.
func (f *guestFile) Patch(patches []webdav.Proppatch) ([]webdav.Propstat, error) {
	done := webdav.Propstat{Status: http.StatusOK}
	for _, patch := range patches {
		for _, p := range patch.Props {
			if p.XMLName.Local == "Win32LastModifiedTime" && !patch.Remove {
				if t, err := http.ParseTime(string(p.InnerXML)); err == nil {
					if err := f.files.client.Load().Chtimes(f.path, time.Now(), t); err != nil {
						return nil, err
					}
				}
			}
			done.Props = append(done.Props, webdav.Property{XMLName: p.XMLName})
		}
	}
	return []webdav.Propstat{done}, nil
}
