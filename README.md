# vm

一個 `vm.exe`，在 Windows 上建立和使用 Linux 虛擬機。不用安裝、不用管理員權限。給 x64 的 Windows 用，在 ARM 的 Windows 上要[換一份 QEMU](#qemu)。

從[最新的發行版](https://github.com/linzeyan/vm/releases/latest)下載 `vm-<版本>-windows-amd64.zip`，解開就能用。裡面有兩個程式：

- `vm.exe`：在命令列用，下面的〈用法〉。第一次用時會問 [QEMU](#qemu) 要從哪裡來。
- `vm-gui.exe`：點兩下就打開的[視窗](#視窗)，做的事一樣，不用記指令。它要和 `vm.exe` 放在同一個資料夾。

## 用法

```
vm new                   建立一台 ubuntu 並開機，第一次會下載 Ubuntu（約 240 MB）
vm new --os debian       裝別的系統，見下面的「系統」。名稱預設就是系統的名稱
vm new dev               名稱自己取；同名的已經存在時就要自己取
vm new dev --user me     使用者名稱也自己取
vm                       進入 shell（只有一台時）
vm shell dev             進入指定的那台，沒開機會先開
vm shell dev "ls | wc"   執行一行指令，結束代碼會傳回來
vm run dev "ls | wc"     同上，但沒開機就不執行，也不會去開它
vm ls                    列出所有 VM
vm new dev --init a.sh   建立後執行 a.sh 來設定環境，見下面的「初始化腳本」
vm new dev --cpu 4 --mem 4G --disk 40G     建立時就指定規格，可以只寫其中一項
vm init dev              再跑一次初始化腳本，不用再寫是哪一個
vm init dev b.sh         改跑別的腳本，之後就記得這一個
vm start dev
vm stop dev              正常關機；--force 直接斷電
vm set dev --cpu 4 --mem 4G --disk 40G     調整規格，可以只寫其中一項
vm port dev              看 VM 有哪些 port 在 Windows 的 localhost 用得到
vm docker dev on         在 dev 裡安裝並啟用 Docker，見下面的「Docker」；off 停用
vm kubernetes dev on     在 dev 裡安裝並啟用 Kubernetes，見下面的「Kubernetes」；off 停用，rm 刪除
vm cluster kube new      用三台新的 VM 建立 Kubernetes 叢集；start、stop、rm 一次處理整個叢集
vm rm dev                刪除 VM 和裡面所有的檔案；--yes 不詢問
vm qemu                  看現在用哪一份 QEMU，也可以下載或換一份
vm update                更新 vm.exe；vm update off 關掉自動更新，on 再打開
vm version
```

- 每台預設 2 vCPU、2 GB 記憶體、20 GB 硬碟。硬碟檔只佔實際用量。
- CPU 和記憶體改完要重開 VM。硬碟馬上變大，但只能加大，不能縮小。
- 使用者名稱預設 `dev`，`sudo` 不用密碼。VM 名稱和使用者名稱建立後不能改。
- 關掉終端機視窗，VM 會繼續跑，要用 `vm stop` 關機。
- VM 裡的 `/mnt/c` 就是 Windows 的 `C:\`，權限跟你的 Windows 帳號一樣。
- Windows 的 `V:` 就是 VM 的硬碟，`V:\home\<使用者名稱>` 是家目錄。第二台用 `W:`，以此類推，`vm ls` 看得到。
- 指令只有一個參數時照原樣交給 shell，可以用 `|`、`$HOME`；有多個參數時，每個參數都當成純文字。

## 視窗

`vm-gui.exe` 不需要 GPU，也不用另外裝東西。左邊是所有的 VM，下面是整台電腦的 CPU，和剩下的記憶體、C 槽空間。選一台 VM 會看到：

- **總覽**：CPU、記憶體、硬碟的用量，開啟終端機、檔案、VS Code 的按鈕，還有 Windows 連得到的連接埠。
- **記錄**：初始化腳本、開機、背景程式和 QEMU 的輸出。
- **設定**：調整規格、執行初始化腳本、啟用 Docker 和 Kubernetes、刪除。

左邊還有「[Docker](#docker)」（容器、映像檔、Volume、網路、建置）和「[Kubernetes](#kubernetes)」。

視窗開著時，用 `vm` 指令做的改變也會馬上出現在裡面。關掉視窗，VM 和正在做的事都會繼續。

在左下角的「設定」打開「關掉視窗後留在系統匣」，工作列右邊就會有圖示：點它打開視窗，按右鍵可以直接開機、關機。選「結束」只關掉這個程式，不會關掉 VM。

`vm-gui.exe` 一次只開一個。再執行一次，會把已經開著的視窗叫到前面。

## Docker

在視窗左邊的「容器」按「啟用 Docker」，或執行 `vm docker dev on`。它會在那台 VM 裡安裝 Docker（約 110 MB），之後開機就會自己啟動。每種系統都可以：Ubuntu、Debian、Fedora、Rocky、AlmaLinux 裝 Docker 官方的套件，Arch、Alpine、openSUSE 裝系統自己的。

啟用後打開**新的**終端機，`docker`、`docker compose`、`docker buildx` 都能直接用，不用 `sudo`。容器對外的連接埠和 VM 裡其他程式一樣，用 Windows 的 `localhost` 就連得到。

有網頁的容器也可以用名稱打開，不用對外開連接埠：容器 `web` 是 `http://web.localhost`，Compose 專案 `shop` 的服務 `api` 是 `http://api.shop.localhost`。它用的是 Windows 的連接埠 80，所以一次只有一台 VM 能用，先開機的先拿到；80 已經有別的程式在用時就沒有名稱可用。瀏覽器和 `curl` 都認得，其他 Windows 程式不一定。映像檔有好幾個連接埠時依序找 80、8080、3000、8000、5000，再來是最小的。

視窗可以做的事：

- **容器**：每個容器的狀態、連接埠、CPU、記憶體；啟動、停止、重新啟動、刪除，打開裡面的終端機，用瀏覽器打開。按「選取」可以一次處理好幾個。Compose 專案是一組，可以整組操作、一起看記錄。點一個容器可以看它的記錄、設定、裡面的檔案和最近兩分鐘的用量；檔案可以存到電腦，也可以放進去。
- **新增容器**：填映像檔、連接埠、環境變數（可以貼上 `.env` 的內容）和要掛載的資料夾，Windows 的資料夾直接寫 `C:\資料:/data`（只能用 C 槽的）。
- **映像檔、Volume、網路**：誰在用、多大；下載映像檔、刪除、清理沒在用的。映像檔可以匯出成一個檔案，再匯入別台，也可以[送到 Kubernetes](#kubernetes)。
- **建置**：`docker build` 和 `docker compose build` 的結果、花多久和過程。

`vm docker dev off` 只停掉服務和所有容器，開機也不再啟動。下載的檔案、容器和資料都留著，再 `on` 不用重新下載。Windows 這邊沒有 `docker` 指令，用 `vm run dev docker ps` 或 VM 的終端機。

## Kubernetes

用的是 [k3s](https://k3s.io/)。有三種做法，都在視窗左邊的「Kubernetes」，也都有指令：

| | 節點是什麼 | 適合 |
|---|---|---|
| 一個節點 | VM 本身 | 執行自己的程式，不用送映像檔 |
| 同一台 VM 的叢集 | VM 裡的容器 | 要有好幾個節點，又要省記憶體 |
| 好幾台 VM 的叢集 | 每個節點一台 VM | 要像正式環境，例如試一台關機會怎樣 |

**一個節點**：按「啟用 Kubernetes」，或執行 `vm kubernetes dev on`。它和這台的 Docker 共用映像檔，所以 `docker build` 做好的映像檔可以直接用，不用推到別的地方；YAML 裡的標籤不要用 `latest`，或寫上 `imagePullPolicy: IfNotPresent`，不然 Kubernetes 會先去網路上找。還沒有 Docker 的話會一起裝。Kubernetes 的容器在「容器」頁自成一組，只能看。

**同一台 VM 的叢集**：按「建立叢集…」，它會新增一台 VM，也可以選既有的。或執行：

```
vm kubernetes dev on --nodes 3       在 dev 裡建立三個節點，最多 10 個
vm kubernetes dev load web:1         把 Docker 的映像檔 web:1 送進每個節點
vm kubernetes dev rm                 刪除它，和裡面建立過的所有東西；--yes 不詢問
```

- 每個節點是一個容器，用 [k3d](https://k3d.io/) 建立，第一次下載約 130 MB。在「容器」頁的「Kubernetes 的容器」看得到，只能看：不要自己停止或刪除它們。它們的 Volume 不會列出來。停用以後，`docker container prune` 也會刪掉它們。
- 節點有自己的映像檔，不用 Docker 的。`docker build` 做好後，在「映像檔」頁那一列的選單按「送到 Kubernetes」，或用上面的 `load`。重新 build 之後要再送一次。YAML 裡的標籤和上面一樣，不要用 `latest`。
- 節點的數量建立後不能改，要先 `rm`。

**好幾台 VM 的叢集**：在「建立叢集…」選「每個節點一台虛擬機」，或執行：

```
vm cluster kube new                                  新增三台 VM：kube-1、kube-2、kube-3，每台 1 vCPU、3 GB
vm cluster kube new --nodes 5 --cpu 2 --mem 4G       台數和規格自己決定，也可以加 --os、--disk
vm cluster kube new dev                              用已經有的 dev，不夠三台的部分再新增
vm cluster kube stop                                 整個叢集關機；start 開機
vm cluster kube rm                                   刪除叢集，見下面
```

- 規格最高的那台負責管理，也會執行 Pod。它是整個叢集的中心，關機時其他台的 Pod 繼續執行，但不能做任何改變。
- 建立到一半失敗的話，再執行一次同樣的 `new`，會從停下來的地方接著做。
- `rm` 會刪掉為叢集新增的 VM。原本就有的 VM 會留著，只移除裡面的 Kubernetes 和它的資料。
- 這種叢集不用 Docker，用自己的映像檔。要用自己做的映像檔，先推到映像檔的倉庫。
- VM 之間有自己的網路 `198.19.0.x`，Windows 和別台電腦都連不到。

`kubectl` 在負責管理的那台 VM 裡直接能用，例如 `vm run dev kubectl get pods`。有網頁的服務可以用名稱打開：`default` 命名空間的服務 `web` 是 `http://web.default.k8s.localhost`，和 [Docker 的名稱](#docker)一樣用 Windows 的連接埠 80。沒有裝 Traefik（Ingress 和 Gateway）和 metrics-server，需要的話自己加。

視窗可以做的事：

- **工作負載**：準備好幾個 Pod、要幾個；增加、減少、重新啟動、刪除。點一個就看它的 Pod。
- **Pod**：記錄，或是它為什麼跑不起來；打開裡面的終端機、刪除。
- **服務、節點**：打開服務的網頁；每個節點的狀態、位址和規格。
- **所有資源**：Kubernetes 有的每一種東西，`kube-system` 裡的和自己加的種類（CRD）也算。點一個可以看它的 YAML 和狀況，也可以刪除。
- **套用 YAML**：選一個檔案，等於 `kubectl apply`。

`vm kubernetes dev off` 只停掉服務和所有 Pod，開機也不再啟動。下載的檔案和建立過的東西都留著，再 `on` 不用重新下載。

## 系統

| `--os` | 系統 | 下載 | 裝套件的指令 |
|---|---|---|---|
| `ubuntu`（預設） | Ubuntu 24.04 | 240 MB | `apt-get` |
| `ubuntu26` | Ubuntu 26.04 | 400 MB | `apt-get` |
| `debian` | Debian 13 | 330 MB | `apt-get` |
| `fedora` | Fedora 45 | 580 MB | `dnf` |
| `arch` | Arch Linux | 550 MB | `pacman` |
| `alpine` | Alpine 3.24 | 180 MB | `apk` |
| `rocky` | Rocky Linux 10 | 570 MB | `dnf` |
| `alma` | AlmaLinux 10 | 520 MB | `dnf` |
| `opensuse` | openSUSE Leap 16.1 | 340 MB | `zypper` |

下面寫的功能每一種都能用。只有 Alpine 要注意：用 VS Code 的 Remote - SSH 開資料夾、開終端機都實測可以，但 [VS Code 官方不支援](https://code.visualstudio.com/docs/remote/ssh#_remote-ssh-limitations)，有些擴充套件可能不能用。Arch 第一次開機會先更新整個系統。

## QEMU

虛擬機由 [QEMU](https://www.qemu.org/) 執行，它不在 `vm.exe` 裡。第一次需要時會跳出視窗，選「下載」（約 48 MB，解開後約 140 MB）或「設定路徑」（用你已經有的）。也可以用指令：

```
vm qemu download                 下載並記住，之後換版本時自動下載新的
vm qemu C:\tools\qemu            用這個資料夾裡的 QEMU，要有 qemu-system-x86_64.exe 和 qemu-img.exe
vm qemu qemu-11.2.0-1-windows-amd64.zip     用從發行版下載的檔案
```

先把 `qemu-11.2.0-1-windows-amd64.zip` 放在 `vm.exe` 旁邊的話，會直接用它，不會再問。

在腳本裡或由其他程式執行時不會跳視窗，只會回報錯誤。

在 ARM 的 Windows 上，下載的這一份一開機就會結束，要用 `vm qemu` 換成 ARM64 版的 QEMU。ARM 的處理器不能直接執行 x64 的 Ubuntu，只能純模擬，會慢很多。

## 更新

`vm.exe` 會自己更新，旁邊有 `vm-gui.exe` 的話也一起換：有 VM 開著時，開機 1 分鐘後檢查一次，之後每天一次。下載的檔案會核對 SHA-256。開著的 VM 不受影響，下一個指令開始用新版。放在不能寫入的資料夾時不會更新，原因寫在 `helper.log`。

## 從 Windows 用 VM 的檔案

開機後幾秒，檔案總管就會出現「VM 的名稱 (V:)」。用的是你在 VM 裡的帳號的權限，不能改的檔案會顯示成唯讀。

- 超過 50 MB 的檔案讀不出來，這是 Windows 的限制。在 VM 裡用 `cp` 複製到 `/mnt/c`。
- VM 的硬碟剩不到 50 MB 時，不能從 Windows 存檔到 `V:`，程式會說配額不足。更大的檔案放不下時，有些程式不會說沒存成功。兩種情況舊的檔案都不變。
- 檔名有 `?`、`:` 這類 Windows 不允許的字元時，`V:` 裡看不到。
- VM 裡改過的檔案，Windows 大約 1 秒內看得到，開著的檔案總管視窗也會自己更新。例外：Windows 剛找過、當時還不存在的檔案，最多要等 60 秒。
- 檔案總管顯示的剩餘空間是 VM 的硬碟，不是 C 槽。VM 的硬碟檔放在 C 槽，會用到多少就長多大，所以 C 槽也要留空間。
- 適合看檔案、改設定、複製東西。大量小檔案很慢（讀 200 個約 3 秒），專案用 VS Code 的 Remote - SSH 開。

## 連到 VM 裡的服務

VM 裡的程式一開始監聽某個 port，Windows 的 `localhost` 同一個 port 就連得到，大約晚 1 秒，不用設定。只限 TCP，只開在本機，別台電腦連不到。

```
vm port dev                  列出目前轉發的 port
vm port dev 8080:80          localhost:8080 也連到 VM 的 80，會記住
vm port dev 8080 --remove    取消
```

port 已經被 Windows 的程式（包含 WSL）用掉時不會去搶，`vm port` 會標出來，改用上面的方式換一個號碼。

## 硬碟和記憶體怎麼還給 Windows

- 硬碟：VM 裡刪掉檔案後，`disk.qcow2` 裡的空間會留著重複使用。關機或開機時，如果有 1 GB 以上（而且超過使用量的 1/5）沒在用，就重做一份較小的硬碟檔。這時 C 槽要有放得下新檔的空間，做完舊檔就刪掉。
- 記憶體：VM 閒置 1–3 分鐘後，把沒在用的記憶體還給 Windows 七成，留三成讓你再用時不必等；閒置滿一小時，留的也還。Windows 需要記憶體時，可能更早就把留的收走。檔案快取要閒置約 5 分鐘以上才算沒在用。工作管理員裡「已認可」的數字不會變少。
- C 槽滿了的時候，VM 會停住，資料不會壞，`vm ls` 顯示 `waiting for disk space`。清出空間後它會自己繼續。

## 初始化腳本

一般的 bash 腳本，用你在 VM 裡的帳號執行，需要 root 的地方寫 `sudo`。例如在 Ubuntu 或 Debian：

```bash
set -e
sudo apt-get update
sudo apt-get install -y git build-essential
cp gitconfig ~/.gitconfig        # 和腳本放在同一個資料夾的檔案
```

要把 shell 從 bash 換成別的，也寫在這裡：

```bash
sudo apt-get install -y zsh
sudo chsh -s /usr/bin/zsh "$USER"
```

- 腳本在 C 槽時，會在它所在的資料夾執行，可以直接用旁邊的檔案。
- 腳本失敗，或是跑到一半視窗關了、電腦斷電，VM 都會留著，輸出存在 `init.log`。`vm ls` 會顯示 `init unfinished`，用 `vm init dev` 從頭重跑（上一次的如果還在 VM 裡跑，會先等它結束），所以腳本最好寫成可以重複執行。開機時不會自己重跑。

## 在 VM 裡執行 Windows 程式

```
powershell.exe                              這四個可以直接打：powershell.exe、cmd.exe、explorer.exe、clip.exe
/mnt/c/Windows/System32/ipconfig.exe        其他的寫完整路徑
cmd.exe /c type /mnt/c/temp/a.txt           /mnt/c 開頭的參數會自動換成 C:\...
/mnt/c/Windows/notepad.exe "$(wslpath -w ~/a.txt)"         VM 裡的檔案要自己轉換路徑，或用相對路徑
explorer.exe .                              用檔案總管開目前的資料夾
code .                                      用 Windows 的 VS Code 開 VM 裡的資料夾
wslpath -w .                                轉換路徑，-u 是反方向
```

- 輸入、輸出、結束代碼、Ctrl+C 都跟一般指令一樣，中文輸出是 UTF-8。
- 環境變數要列在 `WSLENV` 裡才會傳給 Windows 程式，寫法跟 WSL 一樣，例如 `FOLDER=/mnt/c/temp WSLENV=FOLDER/p cmd.exe /c set FOLDER`。名稱後面加 `/p` 或 `/l` 會轉換路徑，多個名稱用 `:` 隔開。
- 放在 VM 硬碟裡的 `.exe` 也能執行，要先 `chmod +x`，檔案不能超過 50 MB。
- Windows 進不去目前的資料夾時（例如名稱有 `:`），程式會在 `C:\Windows` 執行。
- 沒有把 Windows 的 PATH 加進來，等於 WSL 設了 `appendWindowsPath = false`。
- 這代表 VM 裡的程式能用你的帳號在 Windows 上執行任何東西，跟 WSL 相同。不信任的程式不要在 VM 裡跑。

## VS Code 和 ssh

每台 VM 都可以用 `ssh vm-<名稱>` 連線，例如 `ssh vm-dev`。VS Code 要先裝 Remote - SSH 擴充套件，再選 Connect to Host → `vm-dev`。VM 要先開機。

設定寫在 `~\.local\share\vm\ssh_config`，並在你的 `~\.ssh\config` 最前面加一行 `Include`，其他內容不動。

## 給其他程式用

指令最前面加 `--json`，例如 `vm --json ls`。`ls` 和 `port` 在 stdout 輸出 JSON；stderr 每一行是一個 JSON 物件，回報進度和錯誤。[VDITerm](https://github.com/linzeyan/VDITerm) 的虛擬機功能就是這樣用的。

`vm --json ls` 是陣列，每台一個物件：`name`、`system`（`--os` 的值）、`state`（`stopped`、`running`、`waiting for disk space`）、`cpus`、`memoryMB`、`usedGB`、`diskGB`、`drive`（沒掛上就是空字串）、`ready`（開著，而且已經登入得進去）、`resized`（CPU 或記憶體改了，下次開機才生效）、`init`（初始化腳本：`running`、`unfinished`、`done`，沒有腳本就是空字串）、`docker`（Docker 有沒有啟用）、`dockerInstalled`（Docker 有沒有裝在裡面，停用後還在）、`kubernetes`（Kubernetes 的管理端在不在這台，單獨一台或叢集都算）、`kubernetesInstalled`（Kubernetes 有沒有裝在裡面，停用後還在）、`kubernetesNodes`（節點是這台裡的幾個容器，這台自己就是節點的話是 0）、`cluster`（屬於哪個叢集，沒有就是空字串）、`madeForCluster`（是不是為叢集新增的，刪除叢集時會一起刪）。

另外還有：`user`、`script`（初始化腳本在 Windows 的路徑，沒有就是空字串）、`folder`（放這台所有檔案的資料夾）。

`vm --json watch` 一直執行：先印一行，內容和 `ls` 一樣，之後有任何改變就再印一行，直到它的 stdin 關閉。開著的 VM 多了 `load`（所有 CPU 合起來用了百分之幾，0 就不寫）、`heldMB`（目前佔用 Windows 多少記憶體），多了 `names`（`web.localhost` 這種名稱會連到它的容器，不會就不寫），每台多了 `ports`（格式和 `port` 一樣）。要持續知道狀態時用這個，不要一直執行 `ls`：每執行一次，開著的 QEMU 會多佔 4 個 handle，到關機才還。

`vm --json port NAME` 也是陣列：`windows`、`machine`、`problem`（空字串代表能用）、`added`（使用者自己加的，可以移除；其他的會跟著 VM 裡的程式出現和消失）。

`vm --json docker NAME watch` 一直執行，直到它的 stdin 關閉：先印一行，之後 Docker 有任何改變就再印一行，容器在執行時每 2 秒更新用量。每一行是一個物件：

- `on`：Docker 有沒有回應。沒有時，下面的都是空的。
- `containers`：`id`、`name`、`project`、`service`（Compose 的，沒有就是空字串）、`pod`（Kubernetes 的，`命名空間/Pod/容器`，沒有就是空字串）、`node`（它是不是 Kubernetes 的節點）、`image`、`imageID`、`created`（1970 年起的秒數）、`state`（Docker 的用詞）、`exitCode`、`load`（佔 VM 所有 CPU 的百分之幾）、`heldMB`、`ports`（VM 這邊的號碼，Windows 的見 `ls`）、`volumes`、`networks`、`address`（在瀏覽器裡的名稱，例如 `web.localhost`；看起來沒有網頁就是空字串）。
- `images`：`id`、`names`、`mb`、`created`。`volumes`：`name`、`project`。`networks`：`name`、`driver`、`subnet`、`project`。

`vm --json docker NAME logs CONTAINER…` 印出最後 5000 行記錄和之後的每一行，直到 stdin 關閉。好幾個容器時平分這 5000 行（每個至少 100 行），每行前面是「名稱 | 」；有一個讀不到時，它的那一行寫的是原因。`vm --json docker NAME files CONTAINER PATH` 印出執行中的容器裡一個路徑的內容，容器裡沒有 shell 也可以。`folder` 是 `true` 時看 `entries`（`name`、`kind`（`folder`、`file`、`other`，連結看它指到的）、`to`（連結指到哪）、`bytes`、`changed`），不然看 `bytes` 和 `text`（最前面 1 MB，不是文字就是 `null`）。`vm --json docker NAME pull IMAGE` 下載映像檔。其他的事用 `vm run NAME docker …` 做。

`vm --json kubernetes NAME watch` 也是這樣：`NAME` 是管理端在的那台，有任何改變就印一行。每一行是一個物件：

- `on`：Kubernetes 有沒有回應。沒有時，下面的都是空的。
- `nodes`：`name`、`ready`、`server`（管理端）、`version`、`address`、`cpus`、`memoryMB`。
- `workloads`：`kind`（`deployment`、`statefulset`、`daemonset`）、`namespace`、`name`、`ready`、`wanted`、`images`、`created`。
- `pods`：`namespace`、`name`、`state`（和 `kubectl get pods` 的用詞一樣）、`ready`（幾個容器準備好了）、`containers`、`restarts`、`node`、`created`。
- `services`：`namespace`、`name`、`type`、`ports`（只有 TCP）、`address`（在瀏覽器裡的名稱；看起來沒有網頁就是空字串）。

`vm --json kubernetes NAME kinds` 印出它有的所有種類，之後有任何改變就再印一行：每一行是陣列，每種一個物件，有 `name`（`kubectl` 用的，例如 `deployments.apps`）、`kind`、`group`、`namespaced`（在不在命名空間裡）、`count`。`vm --json kubernetes NAME list KIND` 也是這樣，`KIND` 是上面的 `name`；每一行是一個物件，`columns` 是 `kubectl get` 的欄位（沒有 `Name` 和 `Age`），`objects` 每個有 `namespace`（不在命名空間裡就是空字串）、`name`、`created`（0 是它沒有說）、`cells`（和 `columns` 一樣多）。

`vm --json kubernetes NAME logs NAMESPACE POD CONTAINER…` 和 Docker 的 `logs` 一樣。其他的事用 `vm run NAME kubectl …` 做。

`vm --json version` 是 `{"version":"0.1.0","updates":true}`，`updates` 是自動更新有沒有開著。

`vm --json qemu` 是 `{"path":"…"}`，沒有 QEMU 就是空字串，不會下載。`vm --json qemu download` 和 `vm --json qemu PATH` 做完後印出同樣的物件。

stderr 每行一個物件：`event`、`text`（英文說明）。`downloading` 另有 `code`（`qemu`、`vm`、`docker`、`kubernetes` 或系統的名稱），`pulling` 的 `code` 是映像檔的名稱。有 `percent` 的那幾行沒有 `text`。`error` 另有 `code`。

| `event` | 意思 |
|---|---|
| `downloading`、`starting`、`hangs`、`init`、`docker`、`creating`、`kubernetes`、`pulling`、`compacting`、`waiting` | 正在做什麼。`docker` 是正在安裝，也有 `percent`；已經裝好、只要啟動時，`docker` 和 `kubernetes` 的 `code` 是 `start`。`creating` 是正在為叢集新增一台，`kubernetes` 是正在設定一台。`waiting` 是在等別的 vm 指令 |
| `ready`、`done`、`resized`、`off`、`unfinished` | 做完了，或補充說明。`unfinished` 是初始化腳本還沒做完 |
| `warning` | 有一部分不能用，但會繼續 |
| `error` | 失敗，是最後一行 |

`code` 有 `memory`、`disk full`、`missing`、`exists`、`busy`、`still on`（等了 90 秒還沒關機，沒有硬體加速時等 5 分鐘）、`no qemu`（要先下載或設定路徑，什麼都還沒做）、`qemu`（下載、核對或路徑不對）、`download`（系統下載失敗）、`user`（Linux 自己已經有這個使用者或群組）、`init`、`docker`（安裝或停用失敗，看 `docker.log`）、`kubernetes`（同樣，看 `kubernetes.log`）、`cluster`（管理端在這台，只能刪除整個叢集）、`interrupted`、`lost`（連線中斷）、`off`、`usage`。其他錯誤沒有 `code`，直接顯示 `text`。

## 檔案位置

照 [XDG Base Directory](https://specifications.freedesktop.org/basedir/latest/) 分成三個資料夾，都在你的使用者資料夾裡：

| 資料夾 | 內容 |
|---|---|
| `.config\vm\` | `settings.json`：QEMU 的位置、要不要自動更新。`window.json`：關掉視窗後要不要留在系統匣 |
| `.local\share\vm\` | `machines\<名稱>\` 是一台 VM：硬碟 `disk.qcow2`、設定 `vm.json`、SSH 金鑰、開機紀錄 `serial.log`、`qemu.log`、`init.log`、`docker.log`、`kubernetes.log`、`helper.log`。`qemu-<編號>\` 是解開的 QEMU，所有 VM 共用；換版本後，舊的等到沒有 VM 在用才刪掉 |
| `.cache\vm\` | 下載的系統，新增 VM 時共用。隨時可以刪，下次需要時再下載 |

- 要放到別的地方（例如 D 槽），先設環境變數 `XDG_CONFIG_HOME`、`XDG_DATA_HOME`、`XDG_CACHE_HOME`，值是上一層的完整路徑，`vm` 會在裡面建一個 `vm` 資料夾。其他用 XDG 的程式也會跟著換位置。這個 `vm` 資料夾只有你的帳號（和系統管理員）能用；但 exFAT、FAT32 的磁碟和有些網路資料夾不能設權限，同一台電腦的其他帳號就能看到 SSH 金鑰、換掉 QEMU，這時 `vm` 每次會提醒一行，照常執行。
- 已經有 VM 時改 `XDG_DATA_HOME`，要先關掉所有 VM，再把 `vm` 資料夾搬過去，不然會找不到它們。
- 公司的電腦如果登出時會把使用者資料夾同步到伺服器（漫遊設定檔），請把 `XDG_DATA_HOME` 設到別的地方，不然會連硬碟檔一起同步。
- 要完全移除：關掉所有 VM，刪掉這三個資料夾，再刪掉 `~\.ssh\config` 的 `Include` 那一行。

## 開發

需要 [mise](https://mise.jdx.dev/)，Go、Rust、zig 和 golangci-lint 由它安裝。`test`、`e2e`、`check`、`dist` 會用到 Windows，要在 WSL 或 `vm` 的 VM 裡跑，另外需要 Python 3。其他的在 Mac 也能跑。

```
make setup           安裝工具和 push 前的檢查
make build           編出 build/vm.exe
make gui             編出 build/vm-gui.exe，原始碼在 gui/
make lint            格式和靜態檢查
make test            單元測試（vm.exe 的在 Windows 上跑）
make e2e             真的建立、使用、刪除一台 VM，再用兩台組成叢集，要有 5 GB 可用的記憶體
python3 e2e/e2e.py build/vm.exe debian     同上，換成別的系統，約 5 分鐘
python3 e2e/vscode.py build/vm.exe debian  VS Code 用 Remote - SSH 打開 VM 裡的資料夾，約 4 分鐘；不寫系統就測全部
python3 e2e/speed.py build/vm.exe systems  量每種系統的速度；換成 docker 或 kubernetes 就量那一項，寫幾種系統就只量那幾種
python3 e2e/watch.py LOG 指令    跑這個指令的時候，順便記錄每個 QEMU 的 handle，突然變多就失敗。上面的測試都會自己開
make check           lint + test + e2e
make dist            把 vm.exe、vm-gui.exe 和 QEMU 放到 Windows 的 Downloads\vm\
make package         發行版的檔案，放在 build/package/
```

- 第一次 `make e2e` 或 `make dist` 會下載 QEMU（約 48 MB），並核對 SHA-256。
- VM 開著時也能 `make dist`。背景的 `vm.exe` 繼續用舊版，直到那台 VM 關機。
- `make build VM_RELEASES=http://…` 編出來的 `vm.exe` 會從那個網址找 QEMU 和新版，不連 GitHub。

## 授權

[GPL-3.0](LICENSE)。另外下載的 QEMU 是 GPL v2，來源和原始碼在 [qemu-msys2](https://github.com/linzeyan/qemu-msys2)。

## 贊助

贊助完全自願，不會解鎖任何功能。除了 Ko-fi，也可以用 [USDT 或 BTC](https://linzeyan.github.io/zh-tw/support/)。

<a href="https://ko-fi.com/C7A32D2NFU"><img height="36" src="https://storage.ko-fi.com/cdn/kofi6.png?v=6" alt="Buy Me a Coffee at ko-fi.com"></a>
