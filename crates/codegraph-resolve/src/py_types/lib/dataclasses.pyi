from typing import *

_T = TypeVar("_T")

@overload
# @param cls: the class.
def dataclass(cls: type[_T], /) -> type[_T]: ...
@overload
# @param init: whether `__init__` takes it; @param repr: whether `repr` shows it; @param eq: whether it is compared by its fields; @param order: whether it is ordered; @param unsafe_hash: whether a hash is made; @param frozen: whether it cannot change; @param match_args: whether patterns take it by position; @param kw_only: whether it is given by name only; @param slots: whether it has slots; @param weakref_slot: whether it has a slot for weak references.
def dataclass(*, init: bool = True, repr: bool = True, eq: bool = True, order: bool = False, unsafe_hash: bool = False, frozen: bool = False, match_args: bool = True, kw_only: bool = False, slots: bool = False, weakref_slot: bool = False) -> Callable[[type[_T]], type[_T]]: ...

@overload
# @param default: what is given without one; @param init: whether `__init__` takes it; @param repr: whether `repr` shows it; @param hash: whether the hash counts it; @param compare: whether comparisons count it; @param metadata: what is noted with it; @param kw_only: whether it is given by name only.
def field(*, default: _T, init: bool = True, repr: bool = True, hash: bool | None = None, compare: bool = True, metadata: Any = None, kw_only: bool = ...) -> _T: ...
@overload
# @param default_factory: what makes a missing value; @param init: whether `__init__` takes it; @param repr: whether `repr` shows it; @param hash: whether the hash counts it; @param compare: whether comparisons count it; @param metadata: what is noted with it; @param kw_only: whether it is given by name only.
def field(*, default_factory: Callable[[], _T], init: bool = True, repr: bool = True, hash: bool | None = None, compare: bool = True, metadata: Any = None, kw_only: bool = ...) -> _T: ...
@overload
# @param init: whether `__init__` takes it; @param repr: whether `repr` shows it; @param hash: whether the hash counts it; @param compare: whether comparisons count it; @param metadata: what is noted with it; @param kw_only: whether it is given by name only.
def field(*, init: bool = True, repr: bool = True, hash: bool | None = None, compare: bool = True, metadata: Any = None, kw_only: bool = ...) -> Any: ...

# @param obj: the object; @param changes: the fields that change.
def replace(obj: _T, /, **changes: Any) -> _T: ...
