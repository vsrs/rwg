//! Caller-owned UIA proxies with a view identity. Realize waits on its UIA
//! worker, without holding the tree lock or blocking the application's thread.

#![allow(non_upper_case_globals)]

use super::{
    context::Context,
    table::{self, TableAction, TableRequest},
    util::*,
};
use accesskit_consumer::{FullNodeId, NodeRef};
use std::sync::{Arc, Weak};
use windows::{
    Win32::{
        System::{Com::*, Variant::*},
        UI::Accessibility::*,
    },
    core::*,
};

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IGridItemProvider,
    ITableItemProvider,
    IVirtualizedItemProvider
)]
pub(crate) struct VirtualCell {
    context: Weak<Context>,
    table: FullNodeId,
    generation: String,
    row: usize,
    column: usize,
    row_only: bool,
}

impl VirtualCell {
    pub(crate) fn new(
        context: &Arc<Context>,
        table: FullNodeId,
        generation: String,
        row: usize,
        column: usize,
    ) -> ComObject<Self> {
        Self {
            context: Arc::downgrade(context),
            table,
            generation,
            row,
            column,
            row_only: false,
        }
        .into_object()
    }
    pub(crate) fn row(
        context: &Arc<Context>,
        table: FullNodeId,
        generation: String,
        row: usize,
    ) -> ComObject<Self> {
        Self {
            context: Arc::downgrade(context),
            table,
            generation,
            row,
            column: 0,
            row_only: true,
        }
        .into_object()
    }
}
impl VirtualCell_Impl {
    fn realize(&self) -> Result<()> {
        if self.realized().is_ok() {
            return Ok(());
        }
        let context = self.context.upgrade().ok_or_else(element_not_available)?;
        // UIA normally calls providers on a worker. A synchronous wait from
        // the owner thread cannot service an asynchronous source request.
        let owner = unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(context.hwnd.0, None)
        };
        if owner == unsafe { windows::Win32::System::Threading::GetCurrentThreadId() } {
            context.action_handler.table_error(
                "cannot realize asynchronous table data from the window thread".into(),
            );
            return Err(Error::from_hresult(HRESULT(UIA_E_INVALIDOPERATION as i32)));
        }
        self.request(TableAction::Realize)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            // Never acquire the tree while holding the notification mutex.
            let tick = *context.source_updates.0.lock().unwrap();
            if self.realized().is_ok() {
                return Ok(());
            }
            self.resolve(|_, _| Ok(()))?;
            if !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(context.hwnd.0)) }
                .as_bool()
            {
                return Err(element_not_available());
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                context.action_handler.table_error(format!(
                    "timed out realizing table cell ({}, {})",
                    self.row, self.column
                ));
                return Err(Error::from_hresult(HRESULT(UIA_E_TIMEOUT as i32)));
            }
            let guard = context.source_updates.0.lock().unwrap();
            if *guard != tick {
                continue;
            }
            let _ = context
                .source_updates
                .1
                .wait_timeout(guard, remaining.min(std::time::Duration::from_millis(100)))
                .unwrap();
        }
    }
    fn resolve<T>(&self, f: impl FnOnce(NodeRef<'_>, &Arc<Context>) -> Result<T>) -> Result<T> {
        let context = self.context.upgrade().ok_or_else(element_not_available)?;
        let tree = context.read_tree();
        let table = tree
            .state()
            .node_by_id(self.table)
            .filter(|n| n.class_name() == Some(&self.generation))
            .ok_or_else(element_not_available)?;
        f(table, &context)
    }
    fn realized(&self) -> Result<IRawElementProviderSimple> {
        self.resolve(|table, context| {
            let cell = if self.row_only {
                table::row(table, self.row)
            } else {
                table::item(table, self.row, self.column)
            }
            .ok_or_else(element_not_available)?;
            Ok(context
                .get_or_create_platform_node(cell.id())
                .into_interface())
        })
    }
    fn request(&self, action: TableAction) -> Result<()> {
        // Clone the handler and drop the tree lock before invoking application
        // code, which is permitted to enqueue a UI wake immediately.
        let (handler, table) =
            self.resolve(|table, context| Ok((context.action_handler.clone(), table.locate().0)))?;
        handler.table_action(TableRequest {
            table,
            generation: self.generation.clone(),
            row: self.row as u64,
            column: self.column as u64,
            action,
        });
        Ok(())
    }
}
#[allow(non_snake_case)]
impl IRawElementProviderSimple_Impl for VirtualCell_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        self.resolve(|_, _| Ok(()))?;
        match pattern {
            UIA_GridItemPatternId => self.to_interface::<IGridItemProvider>().cast(),
            UIA_TableItemPatternId => self.to_interface::<ITableItemProvider>().cast(),
            UIA_VirtualizedItemPatternId => self.to_interface::<IVirtualizedItemProvider>().cast(),
            _ => match self.realized() {
                Ok(realized) => unsafe { realized.GetPatternProvider(pattern) },
                Err(_) => Err(Error::empty()),
            },
        }
    }
    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        if let Ok(realized) = self.realized() {
            return unsafe { realized.GetPropertyValue(property) };
        }
        self.resolve(|_, _| Ok(()))?;
        Ok(match property {
            UIA_ControlTypePropertyId => UIA_DataItemControlTypeId.0.into(),
            UIA_IsOffscreenPropertyId => true.into(),
            UIA_GridItemRowPropertyId => (self.row as i32).into(),
            UIA_GridItemColumnPropertyId => (self.column as i32).into(),
            UIA_IsVirtualizedItemPatternAvailablePropertyId => true.into(),
            _ => return Err(element_not_available()),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        Err(Error::empty())
    }
}
#[allow(non_snake_case)]
impl IRawElementProviderFragment_Impl for VirtualCell_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        if let Ok(realized) = self.realized() {
            let fragment: IRawElementProviderFragment = realized.cast()?;
            return unsafe { fragment.Navigate(direction) };
        }
        if direction != NavigateDirection_Parent {
            return Err(Error::empty());
        }
        self.resolve(|table, context| {
            let parent = context
                .virtual_peers
                .lock()
                .unwrap()
                .get(&table.id())
                .filter(|p| self.row_only && p.row == self.row)
                .map_or(table.id(), |p| p.parent);
            Ok(context.get_or_create_platform_node(parent).into_interface())
        })
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        self.resolve(|_, _| Ok(()))?;
        // Include the complete source generation, so sorting/rebinding cannot
        // make an old provider identify a different record at the same index.
        if let Ok(realized) = self.realized() {
            let p: IRawElementProviderFragment = realized.cast()?;
            return unsafe { p.GetRuntimeId() };
        }
        let id = table::runtime_id(
            self.table,
            &self.generation,
            self.row,
            if self.row_only {
                -1
            } else {
                self.column as i32
            },
        );
        Ok(safe_array_from_i32_slice(&id))
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let fragment: IRawElementProviderFragment = self.realized()?.cast()?;
        unsafe { fragment.BoundingRectangle() }
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        self.request(TableAction::Focus)
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        self.resolve(|mut table, context| {
            while let Some(parent) = table.parent() {
                table = parent;
            }
            Ok(context
                .get_or_create_platform_node(table.id())
                .into_interface())
        })
    }
}
#[allow(non_snake_case)]
impl IGridItemProvider_Impl for VirtualCell_Impl {
    fn Row(&self) -> Result<i32> {
        if let Ok(realized) = self.realized() {
            let p: IGridItemProvider = realized.cast()?;
            return unsafe { p.Row() };
        }
        self.resolve(|_, _| Ok(self.row as i32))
    }
    fn Column(&self) -> Result<i32> {
        if let Ok(realized) = self.realized() {
            let p: IGridItemProvider = realized.cast()?;
            return unsafe { p.Column() };
        }
        self.resolve(|_, _| Ok(self.column as i32))
    }
    fn RowSpan(&self) -> Result<i32> {
        let p: IGridItemProvider = self.realized()?.cast()?;
        unsafe { p.RowSpan() }
    }
    fn ColumnSpan(&self) -> Result<i32> {
        let p: IGridItemProvider = self.realized()?.cast()?;
        unsafe { p.ColumnSpan() }
    }
    fn ContainingGrid(&self) -> Result<IRawElementProviderSimple> {
        self.resolve(|table, context| {
            Ok(context
                .get_or_create_platform_node(table.id())
                .into_interface())
        })
    }
}
#[allow(non_snake_case)]
impl ITableItemProvider_Impl for VirtualCell_Impl {
    fn GetRowHeaderItems(&self) -> Result<*mut SAFEARRAY> {
        let p: ITableItemProvider = self.realized()?.cast()?;
        unsafe { p.GetRowHeaderItems() }
    }
    fn GetColumnHeaderItems(&self) -> Result<*mut SAFEARRAY> {
        let p: ITableItemProvider = self.realized()?.cast()?;
        unsafe { p.GetColumnHeaderItems() }
    }
}
#[allow(non_snake_case)]
impl IVirtualizedItemProvider_Impl for VirtualCell_Impl {
    fn Realize(&self) -> Result<()> {
        self.realize()
    }
}
