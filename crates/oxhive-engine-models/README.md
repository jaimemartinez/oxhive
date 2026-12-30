# oxhive-engine-models

What a guest sees when it asks its processor what it is: from the text of `-cpu`, the machine and what this computer can give, to each leaf of CPUID and each register that says a feature.

- `names` gives the names that there are, and which version each one is in a machine. `unavailable` says what a model asks for and this node cannot give; `full` and `fixed` are the two ways of `query-cpu-model-expansion`; `is_model` says if a name is one.
- `Node::kvm` takes a `Kernel`: what KVM offers (`KVM_GET_SUPPORTED_CPUID`, after asking for the tiles of AMX, and the registers of features), CPUID as the computer itself answers it, the frequency of its TSC, and if it takes local machine checks; `Node::translated` is for a machine that is translated.
- `processor` makes a `Processor`, with its warnings, or says why not.
- `Processor::answer` answers one leaf, for who translates; `entries` and `registers` give all of them, for KVM.

`src/data.rs` is made by `packaging/engine/models-data.py` from what a QEMU that runs answers about its models: it is not edited by hand. `packaging/engine/models-same.py` compares each model with the original in the same computer.

The leaves with which the machine speaks as Hyper-V or as Xen are not here: `Processor::others` has what was asked of them.
