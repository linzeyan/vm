package main

import (
	"cmp"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path"
	"path/filepath"
	"sync"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

// Everything is kept where the XDG Base Directory Specification says, on Windows as well.
func configDir() string { return baseDir("XDG_CONFIG_HOME", ".config") }
func dataDir() string   { return baseDir("XDG_DATA_HOME", ".local/share") }
func cacheDir() string  { return baseDir("XDG_CACHE_HOME", ".cache") }

func baseDir(variable, usual string) string {
	base := os.Getenv(variable)
	if !filepath.IsAbs(base) { // The specification says to ignore these.
		user, err := os.UserHomeDir()
		if err != nil {
			panic(err)
		}
		base = filepath.Join(user, usual)
	}
	return filepath.Join(base, "vm")
}

var (
	checking sync.Mutex
	checked  = map[string]bool{}
)

// private makes sure, once per process, that only the user, SYSTEM and Administrators can use one of our folders.
// It makes the folder if there is none and create is on.
func private(dir string, create bool) error {
	checking.Lock()
	defer checking.Unlock()
	if create {
		if err := makePrivate(dir); err != nil {
			return err
		}
	}
	if checked[dir] {
		return nil
	}
	owner, others, err := whoCanUse(dir, 0)
	if errors.Is(err, fs.ErrNotExist) {
		return nil
	}
	if err != nil || !isOurs(owner) || others != 0 {
		kept := keepsPermissions(dir)
		if kept {
			err = putRight(dir)
		}
		if !kept || err != nil && isRemote(dir) {
			tell("warning", "other accounts may be able to change %s, Windows cannot set permissions there", dir)
			err = nil
		}
		if err != nil {
			return err
		}
	}
	checked[dir] = true
	return nil
}

func makePrivate(dir string) error {
	if err := os.MkdirAll(filepath.Dir(dir), 0o700); err != nil {
		return err
	}
	if isRemote(dir) {
		return os.MkdirAll(dir, 0o700)
	}
	sd, err := windows.SecurityDescriptorFromString(onlyUs("P", "OICI"))
	if err != nil {
		return err
	}
	name, err := windows.UTF16PtrFromString(dir)
	if err != nil {
		return err
	}
	sa := windows.SecurityAttributes{SecurityDescriptor: sd}
	sa.Length = uint32(unsafe.Sizeof(sa))
	if err := windows.CreateDirectory(name, &sa); err != nil && !errors.Is(err, windows.ERROR_ALREADY_EXISTS) {
		return &fs.PathError{Op: "mkdir", Path: dir, Err: err}
	}
	return nil
}

// onlyUs is a DACL in SDDL, with the same flags in every entry.
func onlyUs(control, flags string) string {
	dacl := "D:" + control
	for _, who := range []string{me().String(), "SY", "BA"} {
		dacl += "(A;" + flags + ";FA;;;" + who + ")"
	}
	return dacl
}

func me() *windows.SID {
	user, err := windows.GetCurrentProcessToken().GetTokenUser()
	if err != nil {
		panic(err)
	}
	return user.User.Sid
}

func isOurs(sid *windows.SID) bool {
	return sid.Equals(me()) || sid.IsWellKnown(windows.WinLocalSystemSid) || sid.IsWellKnown(windows.WinBuiltinAdministratorsSid)
}

const (
	theLinkItself = windows.FILE_FLAG_OPEN_REPARSE_POINT
	halfDone      = windows.READ_CONTROL // what others can do in a folder that is being put right
)

func openForSecurity(path string, access, flags uint32) (windows.Handle, error) {
	name, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return 0, err
	}
	h, err := windows.CreateFile(name, access, windows.FILE_SHARE_READ|windows.FILE_SHARE_WRITE|windows.FILE_SHARE_DELETE, nil,
		windows.OPEN_EXISTING, windows.FILE_FLAG_BACKUP_SEMANTICS|flags, 0)
	if err != nil {
		return 0, &fs.PathError{Op: "open", Path: path, Err: err}
	}
	return h, nil
}

// whoCanUse returns the owner, and what accounts besides ours can do.
func whoCanUse(path string, flags uint32) (owner *windows.SID, others windows.ACCESS_MASK, err error) {
	h, err := openForSecurity(path, windows.READ_CONTROL, flags)
	if err != nil {
		return nil, 0, err
	}
	defer windows.CloseHandle(h)
	sd, err := windows.GetSecurityInfo(h, windows.SE_FILE_OBJECT, windows.OWNER_SECURITY_INFORMATION|windows.DACL_SECURITY_INFORMATION)
	if err != nil {
		return nil, 0, err
	}
	if owner, _, err = sd.Owner(); err != nil {
		return nil, 0, err
	}
	dacl, _, err := sd.DACL()
	if err != nil || dacl == nil {
		return owner, windows.GENERIC_ALL, nil
	}
	for i := range uint32(dacl.AceCount) {
		var ace *windows.ACCESS_ALLOWED_ACE
		if err := windows.GetAce(dacl, i, &ace); err != nil {
			return nil, 0, err
		}
		if ace.Header.AceType == windows.ACCESS_DENIED_ACE_TYPE {
			continue
		}
		sid := (*windows.SID)(unsafe.Pointer(&ace.SidStart))
		if ace.Header.AceType != windows.ACCESS_ALLOWED_ACE_TYPE || !isOurs(sid) && !sid.IsWellKnown(windows.WinCreatorOwnerSid) {
			others |= ace.Mask
		}
	}
	return owner, others, nil
}

func setSecurity(path string, access, flags uint32, what windows.SECURITY_INFORMATION, sddl string) error {
	sd, err := windows.SecurityDescriptorFromString(sddl)
	if err != nil {
		return err
	}
	h, err := openForSecurity(path, access, flags)
	if err != nil {
		return err
	}
	defer windows.CloseHandle(h)
	if err := windows.SetKernelObjectSecurity(h, what, sd); err != nil {
		return &fs.PathError{Op: "set permissions of", Path: path, Err: err}
	}
	return nil
}

func keepsPermissions(dir string) bool {
	h, err := openForSecurity(dir, windows.FILE_READ_ATTRIBUTES, 0)
	if err != nil {
		return true
	}
	defer windows.CloseHandle(h)
	var flags uint32
	return windows.GetVolumeInformationByHandle(h, nil, 0, nil, nil, &flags, nil, 0) == nil && flags&windows.FILE_PERSISTENT_ACLS != 0
}

func isRemote(dir string) bool {
	root, err := windows.UTF16PtrFromString(filepath.VolumeName(dir) + `\`)
	return err == nil && windows.GetDriveType(root) == windows.DRIVE_REMOTE
}

// putRight shuts others out of a folder that they could use, and puts away what they may have replaced.
func putRight(dir string) error {
	setDACL := func(sddl string) error {
		return setSecurity(dir, windows.WRITE_DAC, 0, windows.DACL_SECURITY_INFORMATION, sddl)
	}
	variable := map[string]string{configDir(): "XDG_CONFIG_HOME", dataDir(): "XDG_DATA_HOME", cacheDir(): "XDG_CACHE_HOME"}[dir]
	instead := "set " + variable + " to another folder"
	owner, _, err := whoCanUse(dir, 0)
	if errors.Is(err, fs.ErrPermission) || err == nil && !isOurs(owner) {
		return notOurs(dir, owner, instead)
	}
	if err != nil {
		return err
	}

	unlock, err := lockFile(filepath.Join(dir, "permissions.lock"), time.Minute)
	if err != nil {
		return err
	}
	defer func() {
		unlock()
		os.Remove(filepath.Join(dir, "permissions.lock"))
	}()
	if owner, others, err := whoCanUse(dir, 0); err == nil && isOurs(owner) && others == 0 {
		return nil // Another vm command has done it while we waited.
	}
	if err := setDACL(onlyUs("P", "OICI") + "(A;;RC;;;WD)"); errors.Is(err, fs.ErrPermission) {
		return notOurs(dir, owner, instead)
	} else if err != nil {
		return err
	}
	if _, others, err := whoCanUse(dir, 0); err != nil || others != halfDone {
		return fmt.Errorf("the permissions of %s stay as they are: %w", dir, cmp.Or(err, error(windows.ERROR_NOT_SUPPORTED)))
	}
	if err := putContentRight(dir); err != nil {
		return err
	}
	if err := putAwayReplaced(dir); err != nil {
		return err
	}
	if err := setDACL(onlyUs("P", "OICI")); err != nil {
		return err
	}
	tell("done", "other accounts could change %s: now only you can, and what they may have replaced is fetched again", dir)
	return nil
}

func notOurs(path string, owner *windows.SID, instead string) error {
	name := "another account"
	if owner != nil {
		name = owner.String()
		if account, domain, _, err := owner.LookupAccount(""); err == nil {
			name = domain + `\` + account
		}
	}
	return fmt.Errorf("%s belongs to %s, so others can change it: make your account its owner, or %s", path, name, instead)
}

// putContentRight goes from the top down, so that nobody can add anything to a folder that is already done.
func putContentRight(dir string) error {
	files, err := os.ReadDir(dir)
	if err != nil {
		return err
	}
	for _, f := range files {
		path := filepath.Join(dir, f.Name())
		isFolder, err := inheritOnly(path)
		if errors.Is(err, fs.ErrNotExist) {
			continue
		}
		if err != nil {
			return err
		}
		if to, err := os.Readlink(path); err == nil {
			return fmt.Errorf("%s leads to %s, and others may have made it do that: delete it, or put there what it leads to", path, to)
		}
		if isFolder {
			if err := putContentRight(path); err != nil {
				return err
			}
		}
	}
	return nil
}

// inheritOnly leaves only the entries that a file or folder has from the folder above.
func inheritOnly(path string) (isFolder bool, err error) {
	owner, _, err := whoCanUse(path, theLinkItself)
	if err == nil && !isOurs(owner) {
		err = setSecurity(path, windows.WRITE_OWNER, theLinkItself, windows.OWNER_SECURITY_INFORMATION, "O:"+me().String())
	}
	if errors.Is(err, fs.ErrPermission) {
		return false, notOurs(path, owner, "delete it if you do not need it")
	}
	if err != nil {
		return false, err
	}
	name, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return false, err
	}
	attributes, err := windows.GetFileAttributes(name)
	if err != nil {
		return false, &fs.PathError{Op: "look at", Path: path, Err: err}
	}
	flags := "ID"
	isFolder = attributes&windows.FILE_ATTRIBUTE_DIRECTORY != 0
	if isFolder {
		flags = "OICIID"
	}
	return isFolder, setSecurity(path, windows.WRITE_DAC, theLinkItself, windows.DACL_SECURITY_INFORMATION, onlyUs("ARAI", flags))
}

// putAwayReplaced makes sure that the programs and images that others could reach are not used any more.
// A machine may be running with this QEMU, so its files stay until removeOldQEMU can delete them.
func putAwayReplaced(dir string) error {
	if dir == dataDir() {
		if _, err := os.Stat(unpackedQEMU()); err == nil {
			old := fmt.Sprintf("%s.%d.old", unpackedQEMU(), time.Now().Unix())
			if err := retry(func() error { return os.Rename(unpackedQEMU(), old) }); err != nil {
				return err
			}
		}
	}
	if dir == cacheDir() {
		for _, s := range systems {
			image := filepath.Join(dir, path.Base(s.image))
			if err := retry(func() error { return os.RemoveAll(image) }); err != nil {
				return err
			}
		}
	}
	if dir != configDir() {
		return nil
	}
	s, err := readSettings()
	if err != nil || !filepath.IsAbs(s.QEMU) {
		return err
	}
	tell("warning", "others could change which QEMU is used, so it is not remembered any more. If you chose it, say so again: vm qemu %s", s.QEMU)
	return editSettings(func(s *settings) { s.QEMU = "" })
}
