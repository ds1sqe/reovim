.text
.globl example
.type example,@function
example:
.long 0
.size example,.-example
.data
.globl value
.type value,@object
value:
.long 42
.size value,.-value
.bss
.globl vacant
.type vacant,@object
vacant:
.zero 16
.size vacant,.-vacant
