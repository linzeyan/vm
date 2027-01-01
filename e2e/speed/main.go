// speed measures the Linux it runs in. It is the same static program everywhere: what differs between two systems is
// their kernel, their file system and their settings. e2e/speed.py runs it as root and reads the JSON that it prints.
package main

import (
	"bytes"
	"compress/flate"
	"encoding/json/v2"
	"fmt"
	"io"
	"log"
	"math/rand/v2"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
)

const folder = "/var/tmp/vm-speed"

func must[T any](v T, err error) T {
	check(err)
	return v
}

func check(err error) {
	if err != nil {
		log.Fatal(err)
	}
}

func main() {
	what, args := os.Args[1], os.Args[2:]
	out := map[string]float64{}
	switch what {
	case "nothing":
		return
	case "system":
		cpu(out)
		kernel(out)
		disk(out, folder)
	case "files":
		disk(out, args[0])
	case "docker":
		docker(out)
	case "usage":
		usage(out, time.Duration(must(strconv.Atoi(args[0])))*time.Second)
	}
	check(json.MarshalWrite(os.Stdout, out, json.Deterministic(true)))
	fmt.Println()
}

func seconds(f func()) float64 {
	start := time.Now()
	f()
	return time.Since(start).Seconds()
}

// median of several runs, in seconds.
func median(runs int, f func()) float64 {
	all := make([]float64, runs)
	for i := range all {
		all[i] = seconds(f)
	}
	slices.Sort(all)
	return all[runs/2]
}

func cpu(out map[string]float64) {
	text := make([]byte, 8<<20)
	random := rand.New(rand.NewPCG(1, 2))
	for i := range text {
		text[i] = "abcdefghij klmnop"[random.IntN(17)]
	}
	compress := func() {
		w := must(flate.NewWriter(io.Discard, flate.DefaultCompression))
		must(w.Write(text))
		check(w.Close())
	}
	out["compress MB/s, one CPU"] = 8 / median(5, compress)
	cpus := runtime.NumCPU()
	out["compress MB/s, all CPUs"] = float64(8*cpus) / median(5, func() {
		var all sync.WaitGroup
		for range cpus {
			all.Go(compress)
		}
		all.Wait()
	})
	from, to := make([]byte, 64<<20), make([]byte, 64<<20)
	copy(to, from)
	out["memory copy GB/s"] = 1 / median(5, func() {
		for range 16 {
			copy(to, from)
		}
	})
}

func kernel(out map[string]float64) {
	const calls = 1_000_000
	out["system call ns"] = 1e9 / calls * median(5, func() {
		for range calls {
			syscall.Getppid()
		}
	})
	const size = 256 << 20
	out["page fault ns"] = 1e9 / (size / 4096) * median(5, func() {
		b := must(syscall.Mmap(-1, 0, size, syscall.PROT_READ|syscall.PROT_WRITE, syscall.MAP_ANON|syscall.MAP_PRIVATE))
		check(syscall.Madvise(b, syscall.MADV_NOHUGEPAGE))
		for i := 0; i < size; i += 4096 {
			b[i] = 1
		}
		check(syscall.Munmap(b))
	})
	self := must(os.Executable())
	out["start a program us"] = 1e6 / 200 * median(3, func() {
		for range 200 {
			check(exec.Command(self, "nothing").Run())
		}
	})
	const turns = 50_000
	there, back := must2(os.Pipe()), must2(os.Pipe())
	go func() {
		runtime.LockOSThread()
		b := make([]byte, 1)
		for {
			if _, err := there[0].Read(b); err != nil {
				return
			}
			must(back[1].Write(b))
		}
	}()
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	b := make([]byte, 1)
	out["switch between threads us"] = 1e6 / turns / 2 * median(3, func() {
		for range turns {
			must(there[1].Write(b))
			must(back[0].Read(b))
		}
	})
	check(there[1].Close())
}

func must2(a, b *os.File, err error) [2]*os.File {
	check(err)
	return [2]*os.File{a, b}
}

func disk(out map[string]float64, folder string) {
	check(os.RemoveAll(folder))
	check(os.MkdirAll(folder, 0o755))
	defer os.RemoveAll(folder)
	block := make([]byte, 1<<20)
	rand.NewChaCha8([32]byte{1}).Read(block)
	big := filepath.Join(folder, "big")
	const mb = 400
	out["write MB/s"] = mb / median(3, func() {
		f := must(os.Create(big))
		for range mb {
			must(f.Write(block))
		}
		check(f.Sync())
		check(f.Close())
	})
	out["read MB/s"] = mb / median(3, func() {
		if os.WriteFile("/proc/sys/vm/drop_caches", []byte("3"), 0) != nil {
			return
		}
		f := must(os.Open(big))
		must(io.CopyBuffer(struct{ io.Writer }{io.Discard}, struct{ io.Reader }{f}, block))
		check(f.Close())
	})
	check(os.Remove(big))

	const files = 5000
	run := 0
	out["small files/s"] = files / median(3, func() {
		run++
		for i := range files {
			name := filepath.Join(folder, strconv.Itoa(run), strconv.Itoa(i%50), strconv.Itoa(i))
			if i < 50 {
				check(os.MkdirAll(filepath.Dir(name), 0o755))
			}
			check(os.WriteFile(name, block[:4096], 0o644))
		}
		syscall.Sync()
	})
	out["delete files/s"] = files / median(3, func() {
		check(os.RemoveAll(filepath.Join(folder, strconv.Itoa(run))))
		syscall.Sync()
		run--
	})
	const commits = 200
	f := must(os.Create(filepath.Join(folder, "journal")))
	out["commit ms"] = 1e3 / commits * median(3, func() {
		for range commits {
			must(f.Write(block[:4096]))
			check(f.Sync())
		}
	})
	check(f.Close())
}

// docker needs no network: its image has only this program in it.
func docker(out map[string]float64) {
	run := func(args ...string) []byte {
		c := exec.Command("docker", args...)
		var problem bytes.Buffer
		c.Stderr = &problem
		b, err := c.Output()
		if err != nil {
			log.Fatalf("docker %s: %s", strings.Join(args, " "), problem.String())
		}
		return b
	}
	check(os.RemoveAll(folder))
	check(os.MkdirAll(folder+"/src", 0o755))
	defer os.RemoveAll(folder)
	check(os.WriteFile(folder+"/speed", must(os.ReadFile(must(os.Executable()))), 0o755))
	for i := range 2000 {
		check(os.WriteFile(fmt.Sprintf("%s/src/%d", folder, i), bytes.Repeat([]byte{byte(i)}, 8192), 0o644))
	}
	check(os.WriteFile(folder+"/Dockerfile", []byte("FROM scratch\nCOPY speed /\nCOPY src /src\n"+strings.Repeat("RUN [\"/speed\", \"nothing\"]\n", 5)+"ENTRYPOINT [\"/speed\"]\n"), 0o644))
	const image = "vm-speed"
	out["build s"] = median(3, func() { run("build", "-q", "--no-cache", "-t", image, folder) })
	out["run a container ms"] = 1e3 * median(7, func() { run("run", "--rm", image, "nothing") })
	inside := map[string]float64{}
	check(json.Unmarshal(run("run", "--rm", image, "files", "/files"), &inside))
	for name, value := range inside {
		if name != "read MB/s" { // only root outside of a container can empty the cache
			out["in a container: "+name] = value
		}
	}
	out["save and load s"] = seconds(func() {
		run("save", "-o", folder+"/image.tar", image)
		run("image", "rm", image)
		run("load", "-i", folder+"/image.tar")
	})
	run("image", "rm", image)
	run("builder", "prune", "-af")
	run("image", "prune", "-f")
}

func usage(out map[string]float64, during time.Duration) {
	busy := func() (busy, all float64) {
		line, _, _ := strings.Cut(string(must(os.ReadFile("/proc/stat"))), "\n")
		for i, field := range strings.Fields(line)[1:9] {
			n := must(strconv.ParseFloat(field, 64))
			all += n
			if i != 3 && i != 4 { // idle, iowait
				busy += n
			}
		}
		return
	}
	busy1, all1 := busy()
	time.Sleep(during)
	busy2, all2 := busy()
	out["CPU % of one"] = 100 * float64(runtime.NumCPU()) * (busy2 - busy1) / (all2 - all1)
	memory := map[string]float64{}
	for line := range strings.Lines(string(must(os.ReadFile("/proc/meminfo")))) {
		f := strings.Fields(line)
		memory[f[0]] = must(strconv.ParseFloat(f[1], 64)) / 1024
	}
	out["memory used MB"] = memory["MemTotal:"] - memory["MemAvailable:"]
	var fs syscall.Statfs_t
	check(syscall.Statfs("/", &fs))
	out["disk used MB"] = float64(fs.Blocks-fs.Bfree) * float64(fs.Bsize) / (1 << 20)
}
