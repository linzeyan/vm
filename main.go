// Command vm creates and runs Linux virtual machines on Windows from one file, without admin rights.
package main

import (
	"bufio"
	"bytes"
	"cmp"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"slices"
	"strings"
	"text/tabwriter"
)

var version = "0.3.3"

const usage = `vm runs Linux machines on Windows.

  vm                       open a shell in your only machine
  vm new [NAME] [--os ubuntu] [--user dev] [--cpu 2] [--mem 2G] [--disk 20G] [--init SCRIPT] [-- CMD...]
                           create a machine and start it; without a NAME it is called like its system,
                           which is ubuntu, ubuntu26, debian, fedora, arch, alpine, rocky, alma or opensuse
                           SCRIPT is a bash script that sets it up, CMD runs after that
  vm init NAME [SCRIPT] [-- CMD...]
                           run the script of the machine again, or another one, which it then remembers
  vm ls                    list the machines
  vm shell NAME [CMD...]   open a shell, or run one command; starts the machine if needed
  vm run NAME CMD...       run a command only if the machine is on
  vm start NAME
  vm stop NAME [--force]   --force cuts the power
  vm set NAME [--cpu 4] [--mem 4G] [--disk 40G]
                           change the size; a disk can only grow
  vm port NAME             show the ports of the machine that Windows reaches at localhost, all of them by itself
  vm port NAME 8080:80     let localhost:8080 lead to port 80 as well; undo it with: vm port NAME 8080 --remove
  vm docker NAME on|off    install Docker in the machine and start it, or stop it
  vm kubernetes NAME on [--nodes 3]
                           the same for Kubernetes, which uses the images and containers of that Docker;
                           with --nodes it is a cluster inside this machine, each node is a container
  vm kubernetes NAME off|rm
                           rm deletes Kubernetes and everything in it
  vm kubernetes NAME load IMAGE...
                           give the nodes that are containers images of Docker, which they do not have by themselves
  vm cluster NAME new [--nodes 3] [--os ubuntu] [--cpu 1] [--mem 3G] [--disk 20G] [MACHINE...]
                           make a Kubernetes cluster of these machines, and of new ones like this until there are enough
  vm cluster NAME start|stop|rm
                           rm deletes the machines that were made for it, and takes Kubernetes out of the others
  vm rm NAME [--yes]       delete a machine and everything in it
  vm qemu                  show which QEMU runs the machines
  vm qemu download|PATH    download it, or use the one in a folder that you have
  vm update [on|off]       install a newer version now, or change whether that happens by itself
  vm version

  vm --json COMMAND...     for programs: ls, port, qemu and version print JSON, and every line on stderr is a JSON object;
                           there is also: vm --json watch; vm --json docker NAME with watch, logs CONTAINER..., files CONTAINER PATH
                           or pull IMAGE; and vm --json kubernetes NAME with watch, kinds, list KIND
                           or logs NAMESPACE POD CONTAINER...
`

var errUsage = problemf("usage", "usage")

func main() {
	args := os.Args[1:]
	if len(args) > 0 && args[0] == "--json" {
		asJSON, args = true, args[1:]
	}
	code, err := run(args)
	switch {
	case errors.Is(err, errUsage) && !asJSON:
		fmt.Fprint(os.Stderr, usage)
		code = 2
	case errors.Is(err, errUsage):
		tellError(err)
		code = 2
	case err != nil:
		tellError(err)
		code = max(code, 1)
		if len(os.Args) == 1 && aloneInConsole() {
			fmt.Fprint(os.Stderr, "\nPress Enter to close this window. ")
			bufio.NewReader(os.Stdin).ReadString('\n')
		}
	}
	os.Exit(code)
}

func run(args []string) (int, error) {
	if len(args) == 0 {
		m, err := onlyMachine()
		if err != nil {
			if _, qemuErr := needQEMU(); qemuErr != nil {
				return 1, qemuErr
			}
			return 1, err
		}
		return enter(m, nil)
	}
	command, args := args[0], args[1:]
	switch command {
	case "help", "-h", "--help", "/?":
		fmt.Print(usage)
		return 0, nil
	case "ls":
		if len(args) != 0 {
			return 2, errUsage
		}
		return 0, list()
	case "watch":
		if len(args) != 0 || !asJSON {
			return 2, errUsage
		}
		return 0, watch()
	case "version":
		if len(args) != 0 {
			return 2, errUsage
		}
		if asJSON {
			s, err := loadSettings()
			if err != nil {
				return 1, err
			}
			return 0, printJSON(struct {
				Version string `json:"version"`
				Updates bool   `json:"updates"`
			}{version, !s.UpdatesOff})
		}
		fmt.Println(version)
		return 0, nil
	case "update":
		return 0, updateCommand(args)
	case "qemu":
		return 0, showQEMU(args)
	case "shell":
		if len(args) == 0 {
			return 2, errUsage
		}
		m, err := openMachine(args[0])
		if err != nil {
			return 1, err
		}
		return enter(m, args[1:])
	case "run":
		if len(args) < 2 {
			return 2, errUsage
		}
		m, err := openMachine(args[0])
		if err != nil {
			return 1, err
		}
		client, err := m.loginIfOn()
		if err != nil {
			return 1, err
		}
		defer client.Close()
		return m.shell(client, commandLine(args[1:]), os.Stdin, os.Stdout)
	case "cluster":
		if len(args) < 2 {
			return 2, errUsage
		}
		return 0, clusterCommand(args[0], args[1], args[2:])
	case "set", "port", "docker", "kubernetes":
		if len(args) == 0 {
			return 2, errUsage
		}
		m, err := openMachine(args[0])
		if err != nil {
			return 1, err
		}
		switch command {
		case "port":
			return 0, m.port(args[1:])
		case "docker":
			return 0, m.docker(args[1:])
		case "kubernetes":
			return 0, m.kubernetes(args[1:])
		}
		return 0, m.set(args[1:])
	case "new":
		m := &Machine{System: defaultSystem, User: defaultUser, CPUs: 2, MemoryMB: 2048, DiskGB: 20}
		if len(args) > 0 && !strings.HasPrefix(args[0], "-") {
			m.Name, args = args[0], args[1:]
		}
		var path string
		flags, err := m.sizeFlags(args, smallestDiskGB, m.newFlags(&path))
		if err != nil {
			return 1, err
		}
		m.Name = cmp.Or(m.Name, m.System)
		command := flags.Args()
		if before := len(args) - len(command) - 1; len(command) > 0 && (before < 0 || args[before] != "--") {
			return 2, errUsage
		}
		var script *initScript
		if path != "" {
			if script, err = readInitScript(path); err != nil {
				return 1, err
			}
			m.InitScript = script.path
		}
		if err := m.create(); err != nil {
			return 1, err
		}
		return startAndInit(m, script, command)
	case "init":
		if len(args) == 0 {
			return 2, errUsage
		}
		m, err := openMachine(args[0])
		if err != nil {
			return 1, err
		}
		path, args := m.InitScript, args[1:]
		if len(args) > 0 && args[0] != "--" {
			path, args = args[0], args[1:]
		}
		if len(args) > 0 {
			if args[0] != "--" {
				return 2, errUsage
			}
			args = args[1:]
		}
		if path == "" {
			return 1, fmt.Errorf("%s has no init script yet, choose one: vm init %s SCRIPT", m.Name, m.Name)
		}
		script, err := readInitScript(path)
		if err != nil {
			return 1, err
		}
		return startAndInit(m, script, args)
	}

	args, force := takeFlag(args, "--force", command == "stop")
	args, yes := takeFlag(args, "--yes", command == "rm")
	if len(args) != 1 {
		return 2, errUsage
	}
	m, err := openMachine(args[0])
	if err != nil {
		return 1, err
	}
	switch command {
	case "start":
		client, err := m.start()
		if err != nil {
			return 1, err
		}
		m.remindOfInit()
		return 0, client.Close()
	case "helper":
		return 0, m.help()
	case "connect":
		return 0, m.connect()
	case "stop":
		return 0, m.stop(force)
	case "rm":
		if !yes && !confirm(fmt.Sprintf("Delete %s and everything in it?", m.Name)) {
			return 1, errors.New("nothing deleted")
		}
		if m.Cluster != "" && m.Kubernetes {
			return 1, problemf("cluster", "%s has the server of the cluster %s, delete all of it: vm cluster %s rm", m.Name, m.Cluster, m.Cluster)
		}
		if m.Cluster != "" {
			return 0, m.removeNode()
		}
		return 0, m.remove()
	}
	return 2, errUsage
}

func takeFlag(args []string, flag string, allowed bool) ([]string, bool) {
	if i := slices.Index(args, flag); allowed && i >= 0 {
		return slices.Concat(args[:i], args[i+1:]), true
	}
	return args, false
}

func confirm(question string) bool {
	fmt.Fprint(os.Stderr, question, " [y/N] ")
	answer, _ := bufio.NewReader(os.Stdin).ReadString('\n')
	return strings.EqualFold(strings.TrimSpace(answer), "y")
}

func enter(m *Machine, command []string) (int, error) {
	client, err := m.start()
	if err != nil {
		return 1, err
	}
	defer client.Close()
	if len(command) == 0 {
		m.remindOfInit()
	}
	return m.shell(client, commandLine(command), os.Stdin, os.Stdout)
}

// startAndInit starts the machine and runs the script in it, if there is one, and then the command.
func startAndInit(m *Machine, script *initScript, command []string) (int, error) {
	endInit := func() {}
	if script != nil {
		var err error
		if endInit, err = m.beginInit(script.path); err != nil {
			return 1, err
		}
	}
	client, err := m.start()
	if err != nil {
		return 1, err
	}
	defer client.Close()
	if script != nil {
		input, output := os.Stdin, io.Writer(os.Stdout)
		if len(command) > 0 {
			input = nil
		}
		if asJSON {
			output = crlf{os.Stdout}
		}
		if err := m.runInit(client, script, input, output); err != nil {
			return 1, err
		}
		endInit()
		tell("done", "the init script is done")
	}
	if len(command) > 0 {
		if script != nil {
			if client, err = m.waitForLogin(); err != nil {
				return 1, err
			}
			defer client.Close()
		}
		return m.shell(client, commandLine(command), os.Stdin, os.Stdout)
	}
	tell("done", "open a shell with: vm shell %s", m.Name)
	return 0, nil
}

// crlf ends lines as a terminal needs it.
type crlf struct{ io.Writer }

func (w crlf) Write(b []byte) (int, error) {
	if _, err := w.Writer.Write(bytes.ReplaceAll(b, []byte("\n"), []byte("\r\n"))); err != nil {
		return 0, err
	}
	return len(b), nil
}

func onlyMachine() (*Machine, error) {
	all, err := machines()
	if err != nil {
		return nil, err
	}
	switch len(all) {
	case 0:
		return nil, errors.New("there is no machine yet, create one with: vm new")
	case 1:
		return all[0], nil
	}
	var names []string
	for _, m := range all {
		names = append(names, m.Name)
	}
	return nil, fmt.Errorf("which one? vm shell %s", strings.Join(names, "|"))
}

// status is what ls shows of a machine.
type status struct {
	Name     string  `json:"name"`
	System   string  `json:"system"`
	State    string  `json:"state"`
	CPUs     int     `json:"cpus"`
	MemoryMB int     `json:"memoryMB"`
	UsedGB   float64 `json:"usedGB"`
	DiskGB   int     `json:"diskGB"`
	Drive    string  `json:"drive"`
	Ready    bool    `json:"ready"`   // it is on and lets us in
	Resized  bool    `json:"resized"` // it has the new CPUs or memory only when it starts again
	Init     string  `json:"init"`

	User   string `json:"user"`
	Script string `json:"script"`
	Folder string `json:"folder"`

	Docker          bool `json:"docker"`
	DockerInstalled bool `json:"dockerInstalled"` // also when it is switched off

	Kubernetes          bool   `json:"kubernetes"` // whether its server runs here
	KubernetesInstalled bool   `json:"kubernetesInstalled"`
	KubernetesNodes     int    `json:"kubernetesNodes"` // how many containers are its nodes, 0 if the machine itself is one
	Cluster             string `json:"cluster"`
	Made                bool   `json:"madeForCluster"` // it goes together with the cluster

	Load   int `json:"load,omitzero"` // of all its CPUs together, in percent, only from watch
	HeldMB int `json:"heldMB,omitzero"`

	Ports []forwarding `json:"ports,omitzero"`
	Names bool         `json:"names,omitzero"` // whether names like web.localhost lead to its containers, only from watch
}

func (m *Machine) newFlags(script *string) func(*flag.FlagSet) {
	return func(flags *flag.FlagSet) {
		flags.StringVar(script, "init", "", "")
		flags.StringVar(&m.System, "os", m.System, "")
		flags.StringVar(&m.User, "user", m.User, "")
	}
}

// outside is what can be told without QEMU.
func (m *Machine) outside() status {
	return status{
		Name: m.Name, System: m.System, State: "stopped", CPUs: m.CPUs, MemoryMB: m.MemoryMB, UsedGB: m.diskUsedGB(), DiskGB: m.DiskGB,
		Init: m.initState(), User: m.User, Script: m.InitScript, Folder: m.path(""),
		Docker: m.Docker, DockerInstalled: m.Docker || m.DockerInstalled,
		Kubernetes: m.Kubernetes, KubernetesInstalled: m.Kubernetes || m.KubernetesInstalled || m.Joined,
		KubernetesNodes: m.KubernetesNodes, Cluster: m.Cluster, Made: m.Made,
	}
}

func (m *Machine) status() status {
	s := m.outside()
	if m.running() {
		s.State, s.Ready, s.Drive, s.Resized = "running", m.ready(), m.drive(), m.resized()
		if m.diskFull() {
			s.State = "waiting for disk space"
		}
	}
	return s
}

func list() error {
	machines, err := machines()
	if err != nil {
		return err
	}
	all := make([]status, 0, len(machines))
	for _, m := range machines {
		all = append(all, m.status())
	}
	if asJSON {
		return printJSON(all)
	}
	w := tabwriter.NewWriter(os.Stdout, 0, 0, 3, ' ', 0)
	fmt.Fprintln(w, "NAME\tSYSTEM\tSTATE\tCPU\tMEMORY\tDISK\tDRIVE")
	for _, s := range all {
		if s.Init == "running" || s.Init == "unfinished" {
			s.State += ", init " + s.Init
		}
		fmt.Fprintf(w, "%s\t%s\t%s\t%d\t%d MB\t%.1f of %d GB\t%s\n", s.Name, s.System, s.State, s.CPUs, s.MemoryMB, s.UsedGB, s.DiskGB, s.Drive)
	}
	return w.Flush()
}
